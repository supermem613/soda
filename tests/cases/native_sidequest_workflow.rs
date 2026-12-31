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
    fn submit_at(&self, root: &Path, message: &str) -> Oid {
        let result = successful_profile(root, &self.home, &["submit", "-d", message]);
        Oid::from_str(
            result["data"][0]["commit"]
                .as_str()
                .expect("submitted commit"),
        )
        .expect("oid")
    }

    fn command(&self, args: &[&str]) -> Value {
        successful_profile(&self.child, &self.home, args)
    }

    fn stack(&self) -> (Oid, Oid) {
        let first = self.submit_at(&self.child, "first change");
        fs::write(self.child.join("second.txt"), "child second\n").expect("second edit");
        (first, self.submit_at(&self.child, "second change"))
    }

    fn diverge(&self, conflicts: bool) -> Oid {
        fs::write(self.origin.join("upstream.txt"), "new upstream\n").expect("advance origin");
        if conflicts {
            fs::write(self.origin.join(FILES[0].0), "origin first\n").expect("first conflict");
            fs::write(self.origin.join("second.txt"), "origin second\n").expect("second conflict");
        }
        self.submit_at(&self.origin, "upstream")
    }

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

fn profile_output(root: &Path, home: &Path, args: &[&str]) -> soda_rs::CliOutput {
    let mut public_args = vec!["-g".to_owned(), format!("profile.home={}", home.display())];
    public_args.extend(args.iter().map(|arg| (*arg).to_owned()));
    render_at(root, public_args)
}

fn successful_profile(root: &Path, home: &Path, args: &[&str]) -> Value {
    let output = profile_output(root, home, args);
    assert_eq!(
        output.exit_code, 0,
        "public native command {args:?}: {}{}",
        output.stdout, output.stderr
    );
    serde_json::from_str(&output.stdout).expect("native command JSON")
}

fn tip(path: &Path) -> Oid {
    Repository::open(path)
        .expect("open")
        .head()
        .expect("HEAD")
        .target()
        .expect("tip")
}

#[test]
fn rebase_refresh_replays_local_commits_in_order() {
    let fixture = Fixture::new();
    let (first, second) = fixture.stack();
    let upstream = fixture.diverge(false);
    fixture.command(&["sidequest", "refresh", NAME]);
    let repo = Repository::open(&fixture.child).expect("child");
    let mut next = tip(&fixture.child);
    for old in [second, first] {
        let original = repo.find_commit(old).expect("original");
        let replay = repo.find_commit(next).expect("replay");
        assert_eq!(
            replay.parent_count(),
            1,
            "refresh must replay instead of merging"
        );
        assert_eq!(replay.message_bytes(), original.message_bytes());
        for (actual, expected) in [
            (replay.author(), original.author()),
            (replay.committer(), original.committer()),
        ] {
            assert_eq!(actual.name_bytes(), expected.name_bytes());
            assert_eq!(actual.email_bytes(), expected.email_bytes());
            assert_eq!(actual.when(), expected.when());
        }
        next = replay.parent_id(0).expect("one parent");
    }
    assert_eq!(next, upstream);
    assert_eq!(tip(&fixture.origin), upstream);
    let current = tip(&fixture.child);
    fixture.command(&["sidequest", "refresh", NAME]);
    assert_eq!(tip(&fixture.child), current);
    assert_eq!(fixture.status()["data"]["summary"]["clean"], true);
    assert_eq!(
        fs::read(fixture.child.join("upstream.txt")).expect("origin bytes"),
        b"new upstream\n"
    );
}

#[test]
fn rebase_nested_refresh_and_finish_use_the_immediate_origin() {
    let fixture = Fixture::new();
    fixture.stack();
    let started = fixture.command(&["sidequest", "start", "nested", "-s", "off"]);
    let nested = PathBuf::from(started["data"][0]["path"].as_str().expect("nested child"));
    fs::write(nested.join("nested.txt"), "nested\n").expect("child change");
    fixture.submit_at(&nested, "nested work");
    fs::write(fixture.child.join("parent.txt"), "parent\n").expect("parent change");
    let parent = fixture.submit_at(&fixture.child, "advance parent");
    fixture.command(&["sidequest", "refresh", "nested"]);
    let replayed = tip(&nested);
    assert_eq!(tip(&fixture.child), parent);
    assert_eq!(
        fs::read(nested.join("parent.txt")).expect("parent bytes"),
        b"parent\n"
    );
    let landed = fixture.command(&["sidequest", "finish", "nested", "-d", "Nested work\n\nBody"]);
    let repo = Repository::open(&fixture.child).expect("parent");
    let commit = repo
        .find_commit(tip(&fixture.child))
        .expect("nested squash");
    assert_eq!(commit.parent_id(0).expect("parent"), parent);
    assert_eq!(commit.message_bytes(), b"Nested work\n\nBody");
    assert_eq!(
        landed["data"][0]["receipt"]["childTip"],
        replayed.to_string()
    );
    assert_eq!(
        fs::read(fixture.child.join("nested.txt")).expect("child bytes"),
        b"nested\n"
    );
    assert_eq!(fixture.status()["data"]["summary"]["stream"], NAME);
    assert_eq!(tip(&fixture.origin), fixture.base);
}

#[test]
fn rebase_refresh_repeats_conflicts_and_preserves_original_until_complete() {
    for abort in [false, true] {
        let fixture = Fixture::new();
        let (_, original) = fixture.stack();
        let pinned = fixture.diverge(true);
        let repo = Repository::open(&fixture.child).expect("child");
        let original_index = fs::read(repo.path().join("index")).expect("index");
        let paused = sidequest_fold::run(
            &["refresh".into(), NAME.into()],
            Some(&fixture.origin),
            &fixture.home,
        )
        .expect("pause");
        assert_eq!(paused["step"], 1, "identify first replay conflict");
        assert_eq!(paused["conflicts"], serde_json::json!([FILES[0].0]));
        fixture.command(&["resolve", FILES[0].0, "-r", "mine"]);
        let again = fixture.command(&["continue"]);
        assert_eq!(again["data"][0]["step"], 2);
        assert_eq!(
            again["data"][0]["conflicts"],
            serde_json::json!(["second.txt"])
        );
        assert_eq!(
            repo.refname_to_id(&format!("refs/sd/streams/{NAME}"))
                .expect("stream"),
            original
        );
        assert_eq!(tip(&fixture.origin), pinned);
        let finish = profile_output(
            &fixture.origin,
            &fixture.home,
            &["sidequest", "finish", NAME, "-f"],
        );
        assert_eq!(finish.exit_code, 1);
        assert!(finish.stdout.contains("in progress"), "{}", finish.stdout);
        if abort {
            fixture.command(&["abort"]);
            assert_eq!(tip(&fixture.child), original);
            assert_eq!(
                fs::read(repo.path().join("index")).expect("restored index"),
                original_index
            );
        } else {
            fs::write(fixture.origin.join("later"), "later").expect("late edit");
            let later = fixture.submit_at(&fixture.origin, "advance while paused");
            fixture.command(&["resolve", "second.txt", "-r", "mine"]);
            fixture.command(&["continue"]);
            assert_eq!(
                repo.revparse_single("HEAD~2")
                    .expect("pinned ancestor")
                    .id(),
                pinned
            );
            let stale = profile_output(
                &fixture.origin,
                &fixture.home,
                &["sidequest", "finish", NAME, "-f"],
            );
            assert!(
                stale.exit_code == 1 && stale.stdout.contains("refresh"),
                "{}",
                stale.stdout
            );
            assert_eq!(tip(&fixture.origin), later);
        }
        assert_eq!(
            fs::read(fixture.child.join(FILES[0].0)).expect("child first"),
            FILES[0].1
        );
        assert_eq!(
            fs::read(fixture.child.join("second.txt")).expect("child second"),
            b"child second\n"
        );
        assert_eq!(fixture.status()["data"]["summary"]["clean"], true);
    }
}

#[test]
fn rebase_continue_protects_edits_to_the_next_conflict_path() {
    for abort in [false, true] {
        let fixture = Fixture::new();
        let (_, original) = fixture.stack();
        let upstream = fixture.diverge(true);
        successful_profile(
            &fixture.origin,
            &fixture.home,
            &["sidequest", "refresh", NAME],
        );
        fixture.command(&["resolve", FILES[0].0, "-r", "mine"]);
        let next = fixture.child.join("second.txt");
        let edit = b"local edit made during the first pause\n";
        fs::write(&next, edit).expect("edit before next replay");

        let blocked = profile_output(&fixture.child, &fixture.home, &["continue"]);
        assert_eq!(blocked.exit_code, 1, "{}", blocked.stdout);
        assert!(
            blocked.stdout.contains("second.txt") && blocked.stdout.contains("sd continue"),
            "{}",
            blocked.stdout
        );
        assert_eq!(fs::read(&next).expect("unsubmitted edit"), edit);
        if abort {
            fixture.command(&["abort"]);
            assert_eq!(tip(&fixture.child), original);
            assert_eq!(fs::read(&next).expect("edit after abort"), edit);
        } else {
            fs::write(&next, b"child second\n").expect("restore after saving the edit");
            let paused = fixture.command(&["continue"]);
            assert_eq!(paused["data"][0]["step"], 2);
            fixture.command(&["resolve", "second.txt", "-r", "mine"]);
            let resumed = fixture.command(&["continue"]);
            assert_eq!(resumed["data"][0]["status"], "refreshed");
            assert_eq!(
                fs::read(&next).expect("resolved content"),
                b"child second\n"
            );
        }
        assert_eq!(tip(&fixture.origin), upstream);
    }
}

#[test]
fn rebase_continue_preserves_ignored_file_recreated_at_a_deleted_path() {
    let fixture = Fixture::new();
    let deleted = FILES[1].0;
    let path = fixture.child.join(deleted);
    fs::write(&path, b"baseline\n").expect("leave second path unchanged");
    fixture.submit_at(&fixture.child, "first change");
    fs::remove_file(&path).expect("delete second path");
    fs::write(fixture.child.join(".gitignore"), format!("{deleted}\n")).expect("ignore output");
    let original = fixture.submit_at(&fixture.child, "stop tracking generated output");
    fs::write(fixture.origin.join(deleted), b"upstream edit\n").expect("modify deleted path");
    let upstream = fixture.diverge(true);
    successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "refresh", NAME],
    );
    fixture.command(&["resolve", FILES[0].0, "-r", "mine"]);
    let generated = b"local output during replay\n";
    fs::write(&path, generated).expect("recreate ignored file");

    let blocked = profile_output(&fixture.child, &fixture.home, &["continue"]);
    assert_eq!(blocked.exit_code, 1, "{}", blocked.stdout);
    assert!(
        blocked.stdout.contains(deleted) && blocked.stdout.contains("sd continue"),
        "{}",
        blocked.stdout
    );
    assert_eq!(fs::read(&path).expect("output after refusal"), generated);
    fixture.command(&["abort"]);
    assert_eq!(fs::read(&path).expect("output after abort"), generated);
    assert_eq!(tip(&fixture.child), original);
    assert_eq!(tip(&fixture.origin), upstream);
}

#[test]
fn rebase_refresh_empty_replay_rolls_back_without_dropping_a_commit() {
    let fixture = Fixture::new();
    let original = fixture.submit_at(&fixture.child, "local");
    for (path, content) in FILES {
        let file = fixture.origin.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("parents");
        fs::write(file, content).expect("same patch");
    }
    let upstream = fixture.diverge(false);
    let output = profile_output(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "refresh", NAME],
    );
    assert_eq!(output.exit_code, 1, "empty replay must fail");
    assert!(
        output.stdout.contains("empty") && output.stdout.contains(&original.to_string()),
        "{}",
        output.stdout
    );
    assert_eq!(tip(&fixture.origin), upstream);
    assert_eq!(tip(&fixture.child), original);
    assert_eq!(fixture.status()["data"]["summary"]["clean"], true);
}

#[test]
fn rebase_finish_default_squashes_only_at_finish() {
    for preserve in [false, true] {
        let fixture = Fixture::new();
        fixture.stack();
        fs::write(fixture.child.join("third.txt"), "third\n").expect("third edit");
        fixture.submit_at(&fixture.child, "third change");
        let upstream = fixture.diverge(false);
        let origin = |args: &[&str]| successful_profile(&fixture.origin, &fixture.home, args);
        origin(&["sidequest", "refresh", NAME]);
        let child = tip(&fixture.child);
        let repo = Repository::open(&fixture.origin).expect("repo");
        assert_eq!(
            repo.graph_ahead_behind(child, upstream).expect("range"),
            (3, 0)
        );
        let tree = repo.find_commit(child).expect("child").tree_id();
        origin(&["config", "set", "sidequest.finishMode", "preserve"]);
        let mut args = vec!["sidequest", "finish", NAME];
        if preserve {
            args.extend(["-F", "preserve"]);
        }
        args.push("-n");
        let plan = origin(&args);
        let mode = if preserve { "preserve" } else { "squash" };
        assert_eq!(plan["data"][0]["finishMode"], mode);
        assert_eq!(plan["data"][0]["commitCount"], 3);
        assert_eq!(
            plan["data"][0]["landingCommitCount"],
            if preserve { 3 } else { 1 }
        );
        assert_eq!(tip(&fixture.origin), upstream);
        assert_eq!(tip(&fixture.child), child);
        args.pop();
        let result = origin(&args);
        let landed = tip(&fixture.origin);
        let commit = repo.find_commit(landed).expect("landed commit");
        assert_eq!(commit.tree_id(), tree);
        if preserve {
            assert_eq!(landed, child);
        } else {
            assert_eq!(commit.parent_count(), 1);
            assert_eq!(commit.parent_id(0).expect("parent"), upstream);
            let subject = commit.summary().expect("UTF-8").expect("subject");
            assert_eq!(subject, format!("Finish sidequest {NAME}"));
            assert_eq!(plan["data"][0]["subject"], subject);
        }
        let receipt = &result["data"][0]["receipt"];
        assert_eq!(receipt["childTip"], child.to_string());
        assert_eq!(receipt["after"], landed.to_string());
        assert_eq!(receipt["finishMode"], mode);
        assert_eq!(
            origin(&["sidequest", "review", NAME])["data"][0]["reviewCommands"],
            receipt["reviewCommands"]
        );
    }
}

#[test]
fn rebase_finish_preserves_commit_ids_and_reviews_full_range() {
    let fixture = Fixture::new();
    let (first, second) = fixture.stack();
    let origin = |args: &[&str]| successful_profile(&fixture.origin, &fixture.home, args);
    let plan = origin(&["sidequest", "finish", NAME, "-F", "preserve", "-n"]);
    assert_eq!(
        plan["data"][0]["next"][0],
        format!("sd sidequest finish {NAME} -F preserve")
    );
    fixture.assert_origin();
    let finished = origin(&["sidequest", "finish", NAME, "-F", "preserve"]);
    assert_eq!(
        tip(&fixture.origin),
        second,
        "finish must fast-forward without a fold"
    );
    let repo = Repository::open(&fixture.origin).expect("origin");
    assert_eq!(
        repo.find_commit(second)
            .expect("landed")
            .parent_id(0)
            .expect("first"),
        first
    );
    assert_eq!(plan["data"][0]["tip"], second.to_string());
    assert_eq!(
        plan["data"][0]["review"]["tdiffCommand"],
        format!("sd tdiff -s {NAME}")
    );
    let receipt = &finished["data"][0]["receipt"];
    assert_eq!(receipt["before"], fixture.base.to_string());
    assert_eq!(receipt["after"], second.to_string());
    let command = format!("sd diff -r {} -t {second}", fixture.base);
    assert_eq!(receipt["reviewCommands"][0], command);
    let review = origin(&["sidequest", "review", NAME]);
    assert_eq!(
        review["data"][0]["reviewCommands"],
        receipt["reviewCommands"]
    );
    let diff = origin(&[
        "diff",
        "-r",
        &fixture.base.to_string(),
        "-t",
        &second.to_string(),
    ]);
    for path in [FILES[0].0, "second.txt"] {
        assert!(diff["data"]
            .as_array()
            .expect("range")
            .iter()
            .any(|row| row["path"] == path));
    }
    assert_eq!(origin(&["status"])["data"]["summary"]["clean"], true);
}

#[test]
fn rebase_finish_retry_after_landing_only_prunes_the_same_instance() {
    let fixture = Fixture::new();
    let (_, tip_id) = fixture.stack();
    fixture.command(&["sidequest", "metadata", NAME, "-p", "run.host=agent"]);
    let list = || successful_profile(&fixture.origin, &fixture.home, &["sidequest", "list"]);
    assert_eq!(list()["data"][0]["metadata"]["run.host"], "agent");
    let finished = fixture.command(&["sidequest", "finish", NAME]);
    assert_eq!(finished["data"][0]["receipt"]["phase"], "landed");
    let landed = tip(&fixture.origin);
    assert_eq!(
        finished["data"][0]["receipt"]["childTip"],
        tip_id.to_string()
    );
    assert_eq!(finished["data"][0]["receipt"]["after"], landed.to_string());
    assert_eq!(list()["data"][0].get("metadata"), Some(&Value::Null));
    let retry = || {
        successful_profile(
            &fixture.origin,
            &fixture.home,
            &["sidequest", "finish", NAME],
        )
    };
    let done = retry();
    assert_eq!(done["data"][0]["receipt"]["phase"], "pruned");
    assert_eq!(retry()["data"][0]["receipt"], done["data"][0]["receipt"]);
    assert_eq!(tip(&fixture.origin), landed);
    assert_eq!(
        fs::read(fixture.origin.join("second.txt")).expect("landed content"),
        b"child second\n"
    );
    assert!(!fixture.child.exists());
}

#[test]
fn rebase_finish_recovers_after_hollowing_before_orphan_registration() {
    let fixture = Fixture::new();
    fixture.stack();
    fixture.command(&["sidequest", "finish", NAME]);
    let landed = tip(&fixture.origin);
    soda_rs::sidequest_registry::mutate_global_sidequests(&fixture.home, |registry| {
        registry.sidequests.get_mut(NAME).expect("landed").state = "active".to_owned();
    })
    .expect("simulate stop after hollowing");
    let retry = successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", NAME],
    );
    assert_eq!(retry["data"][0]["receipt"]["phase"], "pruned");
    assert_eq!(tip(&fixture.origin), landed);
    assert!(!fixture.child.exists());
}

#[test]
fn rebase_finish_retries_the_prepared_squash_without_recreating_it() {
    use soda_rs::sidequest_registry::mutate_global_sidequests;
    let fixture = Fixture::new();
    let (_, child) = fixture.stack();
    let repo = Repository::open(&fixture.origin).expect("origin");
    let parent = repo.find_commit(fixture.base).expect("origin base");
    let tree = repo
        .find_commit(child)
        .expect("child")
        .tree()
        .expect("child tree");
    let sig = parent.author();
    let message = "Pinned  subject\n  with continuation\n\nBody";
    let origin = |args: &[&str]| successful_profile(&fixture.origin, &fixture.home, args);
    let fresh = origin(&["sidequest", "finish", NAME, "-d", message, "-n"]);
    let pinned = repo
        .commit(None, &sig, &sig, message, &tree, &[&parent])
        .expect("prepared commit");
    mutate_global_sidequests(&fixture.home, |registry| {
        let entry = registry.sidequests.get_mut(NAME).expect("sidequest");
        entry.finish_mode = Some(Default::default());
        entry.landing = Some(serde_json::from_value(serde_json::json!({
            "entryId": entry.entry_id, "before": fixture.base.to_string(), "after": pinned.to_string(),
            "childTip": child.to_string(), "finishMode": "squash", "phase": "prepared", "bypassed": false
        })).expect("prepared receipt"));
    }).expect("simulate stop before checkout");
    let preview = origin(&["sidequest", "finish", NAME, "-n"]);
    let commit = repo.find_commit(pinned).expect("pinned commit");
    let subject = commit.summary().expect("UTF-8").expect("subject");
    assert_eq!(fresh["data"][0]["subject"], subject);
    assert_eq!(preview["data"][0]["subject"], subject);
    assert_eq!(preview["data"][0]["finishMode"], "squash");
    let refused = profile_output(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", NAME, "-F", "preserve"],
    );
    assert_eq!(refused.exit_code, 1);
    assert!(refused.stdout.contains("retry without -F or -d"));
    fixture.assert_origin();
    assert_eq!(tip(&fixture.child), child);
    let done = origin(&["sidequest", "finish", NAME]);
    assert_eq!(tip(&fixture.origin), pinned);
    assert_eq!(done["data"][0]["receipt"]["phase"], "pruned");
    assert_eq!(done["data"][0]["receipt"]["childTip"], child.to_string());
}

#[test]
fn rebase_finish_preserves_legacy_entries_and_respects_explicit_squash() {
    let fixture = Fixture::new();
    let (_, child) = fixture.stack();
    let origin = |args: &[&str]| successful_profile(&fixture.origin, &fixture.home, args);
    soda_rs::sidequest_registry::mutate_global_sidequests(&fixture.home, |registry| {
        registry
            .sidequests
            .get_mut(NAME)
            .expect("legacy")
            .finish_mode = None;
    })
    .expect("remove finish mode");
    assert_eq!(
        origin(&["sidequest", "finish", NAME, "-n"])["data"][0]["finishMode"],
        "preserve"
    );
    origin(&["sidequest", "finish", NAME]);
    assert_eq!(tip(&fixture.origin), child);
    let name = "configured-preserve";
    origin(&["config", "set", "sidequest.finishMode", "preserve"]);
    let started = origin(&["sidequest", "start", name, "-s", "off"]);
    assert_eq!(started["data"][0]["finishMode"], "preserve");
    let path = PathBuf::from(started["data"][0]["path"].as_str().expect("child path"));
    fs::write(path.join("extra"), "new\n").expect("new file");
    fixture.submit_at(&path, "first");
    fs::write(path.join("extra"), "changed\n").expect("change");
    fixture.submit_at(&path, "second");
    origin(&["config", "unset", "sidequest.finishMode"]);
    assert_eq!(
        origin(&["sidequest", "finish", name, "-n"])["data"][0]["landingCommitCount"],
        2
    );
    let result = origin(&["sidequest", "finish", "-F", "squash", name, "-d", "Combine"]);
    assert_eq!(result["data"][0]["finishMode"], "squash");
    let repo = Repository::open(&fixture.origin).expect("origin");
    let landed = repo.find_commit(tip(&fixture.origin)).expect("squash");
    assert_eq!(landed.message_bytes(), b"Combine");
    assert_eq!(landed.parent_id(0).expect("parent"), child);
}

#[test]
fn rebase_finish_keeps_cancelled_changes_available_for_preserve() {
    let fixture = Fixture::new();
    fixture.submit_at(&fixture.child, "change");
    for (path, _) in &FILES[..2] {
        fs::write(fixture.child.join(path), "baseline\n").expect("restore baseline");
    }
    fs::remove_file(fixture.child.join(FILES[2].0)).expect("remove addition");
    let reverted = fixture.submit_at(&fixture.child, "undo change");
    let refused = profile_output(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", NAME],
    );
    assert_eq!(refused.exit_code, 1);
    assert!(
        refused.stdout.contains("use -F preserve"),
        "{}",
        refused.stdout
    );
    fixture.assert_origin();
    successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", NAME, "-F", "preserve"],
    );
    assert_eq!(tip(&fixture.origin), reverted);
}

#[test]
fn rebase_finish_refuses_dirty_origin_even_when_no_checkout_is_needed() {
    let fixture = Fixture::new();
    for (path, _) in &FILES[..2] {
        fs::write(fixture.child.join(path), "baseline\n").expect("restore tracked baseline");
    }
    fs::remove_file(fixture.child.join(FILES[2].0)).expect("remove untracked file");
    assert_eq!(fixture.status()["data"]["summary"]["clean"], true);
    fs::write(fixture.origin.join("caller.txt"), "unsaved\n").expect("dirty origin");
    let assert_refused = || {
        let refused = profile_output(
            &fixture.origin,
            &fixture.home,
            &["sidequest", "finish", NAME, "-f"],
        );
        assert_eq!(refused.exit_code, 1, "{}", refused.stdout);
        assert!(refused.stdout.contains("uncommitted"), "{}", refused.stdout);
        assert_eq!(tip(&fixture.child), fixture.base);
        assert_eq!(tip(&fixture.origin), fixture.base);
    };
    assert_refused();
    // Simulate exit after saving the receipt but before the guarded no-op.
    use soda_rs::sidequest_registry::{mutate_global_sidequests, LandingPhase, LandingReceipt};
    mutate_global_sidequests(&fixture.home, |registry| {
        let entry = registry.sidequests.get_mut(NAME).expect("active child");
        entry.landing = Some(LandingReceipt {
            entry_id: entry.entry_id.clone().expect("instance"),
            before: fixture.base.to_string(),
            after: fixture.base.to_string(),
            finish_mode: Default::default(),
            child_tip: None,
            phase: LandingPhase::Prepared,
            bypassed: false,
        });
    })
    .expect("checkpoint prepared finish");
    assert_refused();
    fs::remove_file(fixture.origin.join("caller.txt")).expect("clean origin");
    let done = successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", NAME],
    );
    assert_eq!(
        done["data"][0]["receipt"]["after"],
        fixture.base.to_string()
    );
}

#[test]
fn rebase_finish_rejects_merge_options_and_does_not_batch_refresh() {
    let fixture = Fixture::new();
    let (_, local) = fixture.stack();
    let oid = local.to_string();
    for (args, expected) in [
        (
            vec![NAME, "-F", "preserve", "-d", "fold"],
            "requires squash",
        ),
        (vec![NAME, "-t", &oid], "merge-only"),
        (vec![NAME, "-F", "merge"], "squash or preserve"),
        (vec![NAME, "-F", "preserve", "-F", "squash"], "one mode"),
        (vec!["-a", "-F", "preserve"], "batch finish"),
    ] {
        let mut command = vec!["sidequest", "finish"];
        command.extend(args);
        let refused = profile_output(&fixture.origin, &fixture.home, &command);
        assert!(
            refused.exit_code == 1 && refused.stdout.contains(expected),
            "{}",
            refused.stdout
        );
        fixture.assert_origin();
    }
    let upstream = fixture.diverge(false);
    for flag in ["-n", "-f"] {
        let batch = successful_profile(
            &fixture.origin,
            &fixture.home,
            &["sidequest", "finish", "-a", flag],
        );
        assert_eq!(batch["data"][0]["status"], "needs-refresh");
        assert_eq!(
            batch["data"][0]["next"][0],
            format!("sd sidequest refresh {NAME}")
        );
        assert_eq!(tip(&fixture.origin), upstream);
        assert_eq!(tip(&fixture.child), local);
    }
}

#[test]
fn rebase_refuses_empty_history_even_when_origin_is_current() {
    let fixture = Fixture::new();
    let (_, local) = fixture.stack();
    let repo = Repository::open(&fixture.child).expect("child");
    let parent = repo.find_commit(local).expect("local tip");
    let sig = parent.author();
    let empty = repo
        .commit(
            Some("HEAD"),
            &sig,
            &sig,
            "empty",
            &parent.tree().expect("tree"),
            &[&parent],
        )
        .expect("empty commit");
    repo.reference(&format!("refs/sd/streams/{NAME}"), empty, true, "fixture")
        .expect("stream");
    for verb in ["refresh", "finish"] {
        let refused = profile_output(&fixture.origin, &fixture.home, &["sidequest", verb, NAME]);
        assert_eq!(refused.exit_code, 1, "{verb}: {}", refused.stdout);
        assert!(
            refused.stdout.contains("empty commit"),
            "{}",
            refused.stdout
        );
        assert_eq!(tip(&fixture.origin), fixture.base);
        assert_eq!(tip(&fixture.child), empty);
    }
}

#[test]
fn integration_mode_default_and_snapshot() {
    let fixture = Fixture::new();
    let name = "integration-mode-default";
    let started = successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "start", name, "-s", "off"],
    );
    assert_eq!(
        started["data"][0]["integrationMode"], "rebase",
        "new local sidequest must store rebase"
    );

    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("read sidequest registry"))
            .expect("sidequest registry JSON");
    assert_eq!(registry["sidequests"][name]["integrationMode"], "rebase");
    assert_eq!(registry["sidequests"][name]["finishMode"], "squash");

    let status_before = successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "status", name],
    );
    assert_eq!(status_before["data"][0]["integrationMode"], "rebase");

    let status_after = successful_profile(
        &fixture.origin,
        &fixture.home,
        &[
            "-g",
            "sidequest.integrationMode=merge",
            "sidequest",
            "status",
            name,
        ],
    );
    assert_eq!(status_after["data"][0]["integrationMode"], "rebase");

    let planned = successful_profile(
        &fixture.origin,
        &fixture.home,
        &[
            "-g",
            "sidequest.integrationMode=merge",
            "sidequest",
            "finish",
            name,
            "-n",
        ],
    );
    assert_eq!(planned["data"][0]["integrationMode"], "rebase");
    assert_eq!(planned["data"][0]["landingCommitCount"], 0);
    assert_eq!(planned["data"][0]["subject"], Value::Null);
}

#[test]
fn integration_mode_explicit_merge_and_invalid_reservation() {
    let fixture = Fixture::new();
    let merge_name = "integration-mode-explicit-merge";
    let merge_output = profile_output(
        &fixture.origin,
        &fixture.home,
        &[
            "-g",
            "sidequest.integrationMode=merge",
            "sidequest",
            "start",
            merge_name,
            "-s",
            "off",
        ],
    );
    assert_eq!(
        merge_output.exit_code, 0,
        "explicit sidequest.integrationMode merge must start"
    );
    let merge_started: Value =
        serde_json::from_str(&merge_output.stdout).expect("merge start JSON");
    assert_eq!(merge_started["data"][0]["integrationMode"], "merge");
    assert!(merge_started["data"][0].get("finishMode").is_none());
    let refused = profile_output(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", merge_name, "-F", "preserve"],
    );
    assert_eq!(refused.exit_code, 1);
    assert!(refused.stdout.contains("requires a local rebase sidequest"));
    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("read merge registry"))
            .expect("merge registry JSON");
    assert_eq!(
        registry["sidequests"][merge_name]["integrationMode"],
        "merge"
    );

    let invalid_name = "integration-mode-invalid";
    let invalid_output = profile_output(
        &fixture.origin,
        &fixture.home,
        &[
            "-g",
            "sidequest.integrationMode=sideways",
            "sidequest",
            "start",
            invalid_name,
            "-s",
            "off",
        ],
    );
    assert_ne!(
        invalid_output.exit_code, 0,
        "invalid integrationMode must fail before starting"
    );
    let registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("read invalid registry"))
            .expect("invalid registry JSON");
    assert!(
        registry["sidequests"].get(invalid_name).is_none(),
        "invalid integrationMode must not reserve a sidequest"
    );
}

/// `-M` means the same here as on `sd pull`, and it wins over the setting.
#[test]
fn start_mode_switch_overrides_the_setting() {
    let fixture = Fixture::new();
    for (name, setting, mode, finish) in [
        ("switch-merge", "rebase", "merge", None),
        ("switch-rebase", "merge", "rebase", Some("squash")),
    ] {
        let setting = format!("sidequest.integrationMode={setting}");
        let started = successful_profile(
            &fixture.origin,
            &fixture.home,
            &[
                "-g",
                &setting,
                "sidequest",
                "start",
                name,
                "-M",
                mode,
                "-s",
                "off",
            ],
        );
        assert_eq!(started["data"][0]["integrationMode"], mode);
        // The entry keeps the mode, so later commands do not need the switch.
        let status = successful_profile(
            &fixture.origin,
            &fixture.home,
            &["sidequest", "status", name],
        );
        assert_eq!(status["data"][0]["integrationMode"], mode);
        assert_eq!(status["data"][0]["finishMode"].as_str(), finish);
    }

    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let before = fs::read(&registry_path).expect("read registry");
    for (args, message) in [
        (&["-M", "squash"][..], "must be rebase or merge"),
        (&["-M"][..], "-M requires a value"),
        (&["-M", "merge", "-M", "rebase"][..], "only once"),
        (
            &["-M", "merge", "-e", "review"][..],
            "cannot be used with -e",
        ),
    ] {
        let args = [&["sidequest", "start", "refused"][..], args].concat();
        let refused = profile_output(&fixture.origin, &fixture.home, &args);
        assert_eq!(refused.exit_code, 1, "{}", refused.stdout);
        assert!(refused.stdout.contains(message), "{}", refused.stdout);
    }
    assert_eq!(fs::read(&registry_path).expect("read registry"), before);
}

fn legacy_fixture() -> Fixture {
    let fixture = Fixture::new();
    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let mut registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("read legacy registry"))
            .expect("legacy registry JSON");
    registry["sidequests"][NAME]
        .as_object_mut()
        .expect("legacy entry")
        .remove("integrationMode");
    fs::write(
        &registry_path,
        serde_json::to_vec(&registry).expect("serialize legacy registry"),
    )
    .expect("write legacy registry");
    fixture
}

#[test]
fn integration_mode_missing_legacy_field_uses_merge() {
    let fixture = legacy_fixture();
    successful(
        &fixture.child,
        &["submit", "-d", "clean child before preview"],
    );
    let status = successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "status", NAME],
    );
    assert_eq!(status["data"][0]["integrationMode"], "merge");

    let planned = successful_profile(
        &fixture.origin,
        &fixture.home,
        &["sidequest", "finish", NAME, "-n"],
    );
    assert_eq!(planned["data"][0]["integrationMode"], "merge");
}

#[test]
fn integration_mode_keeps_pr_backed_local_fixtures_unchanged() {
    let fixture = Fixture::new();
    let pr_name = "integration-mode-pr-backed";
    let streams_path = fixture.origin.join(".sd").join("streams.json");
    let mut streams: Value =
        serde_json::from_slice(&fs::read(&streams_path).expect("read stream state"))
            .expect("stream state JSON");
    streams["streams"][pr_name] = serde_json::json!({
        "name": pr_name,
        "createdAt": "2026-09-27T00:00:00Z",
        "remoteBranch": "refs/pull/123/head",
        "pr": {
            "sourceRef": "refs/pull/123/head"
        },
        "tip": fixture.base.to_string()
    });
    fs::write(
        &streams_path,
        serde_json::to_vec(&streams).expect("serialize PR-backed stream state"),
    )
    .expect("write PR-backed stream state");

    let repository = Repository::open(&fixture.origin).expect("open PR-backed origin");
    repository
        .reference(
            &format!("refs/sd/streams/{pr_name}"),
            fixture.base,
            true,
            "fixture PR-backed stream",
        )
        .expect("create local PR-backed stream ref");

    let started_output = profile_output(
        &fixture.origin,
        &fixture.home,
        &[
            "-g",
            "sidequest.integrationMode=merge",
            "sidequest",
            "start",
            pr_name,
            "-e",
            pr_name,
            "-s",
            "off",
        ],
    );
    assert_eq!(
        started_output.exit_code, 0,
        "local PR-backed fixture must start unchanged"
    );
    let started: Value =
        serde_json::from_str(&started_output.stdout).expect("PR-backed start JSON");
    assert_eq!(started["data"][0]["stream"], pr_name);
    assert!(started["data"][0].get("finishMode").is_none());
    assert_eq!(started["data"][0]["status"], "started");

    let status = successful_profile(
        &fixture.origin,
        &fixture.home,
        &[
            "-g",
            "sidequest.integrationMode=rebase",
            "sidequest",
            "status",
            pr_name,
        ],
    );
    assert_eq!(status["data"][0]["prBacked"], true);
    assert_eq!(status["data"][0]["state"], "published");

    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("read PR-backed registry"))
            .expect("PR-backed registry JSON");
    assert_eq!(registry["sidequests"][pr_name]["state"], "published");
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

fn assert_refreshed_sidequest_submits(diverged: bool, conflict: bool) {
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
        fs::write(fixture.child.join(path), b"sidequest change\n").expect("write sidequest commit");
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
        successful(&fixture.child, &["resolve", "origin.txt", "-r", "mine"]);
        // Select the fixture home without changing other test threads.
        let output = crate::support::native_cli::run_in_process_output(
            &fixture.child,
            &fixture.home,
            ["continue"],
        );
        assert!(
            output.status.success(),
            "continue refresh: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fixture.base = origin_tip;
    successful(&fixture.child, &["shelf", "restore", shelf_id, "-p"]);
    let submitted = successful(
        &fixture.child,
        &["submit", "-d", "Commit reviewed content after refresh"],
    );
    assert_submitted_content(&fixture, submitted);
}

#[test]
fn refreshed_sidequest_submits_after_fast_forward() {
    assert_refreshed_sidequest_submits(false, false);
}

#[test]
fn refreshed_sidequest_submits_after_clean_merge() {
    assert_refreshed_sidequest_submits(true, false);
}

#[test]
fn refreshed_sidequest_submits_after_conflicted_merge() {
    assert_refreshed_sidequest_submits(true, true);
}

#[test]
fn up_to_date_refresh_recovers_legacy_tip_without_changing_pending_work() {
    let fixture = legacy_fixture();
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
        let fixture = legacy_fixture();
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
    successful(&fixture.child, &["shelf", "restore", shelf_id, "-p"]);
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
