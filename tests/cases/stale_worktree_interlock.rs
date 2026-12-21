use git2::Repository;
use serde_json::Value;
use soda_rs::git_engine::GitRepository;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use uuid::Uuid;

const TRACKED: &str = "tracked.txt";

struct StaleWorktreeFixture {
    root: PathBuf,
    main: PathBuf,
    home: PathBuf,
}

impl StaleWorktreeFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("soda-stale-worktree-{}", Uuid::new_v4()));
        let main = root.join("main");
        let home = root.join("home");
        fs::create_dir_all(&home).expect("create isolated stale-worktree home");
        fs::write(home.join("empty.gitconfig"), "").expect("write isolated Git config");

        let repository = Repository::init_opts(
            &main,
            git2::RepositoryInitOptions::new().initial_head("main"),
        )
        .expect("initialize stale-worktree repository");
        let mut config = repository
            .config()
            .expect("open stale-worktree Git config")
            .open_level(git2::ConfigLevel::Local)
            .expect("open stale-worktree local Git config");
        config
            .set_str("user.name", "Soda Test")
            .expect("set stale-worktree user.name");
        config
            .set_str("user.email", "soda-test@example.invalid")
            .expect("set stale-worktree user.email");
        fs::write(main.join(TRACKED), "initial\n").expect("write tracked fixture");
        let mut index = repository.index().expect("open stale-worktree index");
        index
            .add_path(Path::new(TRACKED))
            .expect("stage stale-worktree fixture");
        index.write().expect("persist stale-worktree index");
        let tree = repository
            .find_tree(index.write_tree().expect("write stale-worktree tree"))
            .expect("read stale-worktree tree");
        let signature = git2::Signature::now("Soda Test", "soda-test@example.invalid")
            .expect("stale-worktree signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "initial stale-worktree fixture",
                &tree,
                &[],
            )
            .expect("commit stale-worktree fixture");

        let fixture = Self { root, main, home };
        require_ok(fixture.run_sd(&fixture.main, &["init"]));
        fixture
    }

    fn run_sd(&self, cwd: &Path, args: &[&str]) -> Output {
        crate::support::native_cli::run_in_process_output(cwd, &self.home, args)
    }
}

impl Drop for StaleWorktreeFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn require_ok(output: Output) -> Value {
    assert!(
        output.status.success(),
        "sd exited unsuccessfully: status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "sd output was not a JSON envelope: {error}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(envelope["ok"], true, "sd envelope must succeed: {envelope}");
    envelope
}

fn envelope(output: Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "parse fixture CLI JSON: {error}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn head(path: &Path) -> git2::Oid {
    let repository = Repository::open(path).expect("open stale-worktree repository");
    let reference = repository.head().expect("read HEAD");
    reference.target().expect("HEAD target")
}

fn worktree_admin_dir(main: &Path, name: &str) -> PathBuf {
    let repository = Repository::open(main).expect("open repository for worktree admin");
    repository.commondir().join("worktrees").join(name)
}

fn worktree_names(main: &Path) -> Vec<String> {
    let repository = Repository::open(main).expect("open repository for worktree names");
    repository
        .worktrees()
        .expect("list worktrees")
        .iter()
        .filter_map(|name| name.ok().flatten().map(str::to_owned))
        .collect()
}

fn records(envelope: &Value) -> &[Value] {
    envelope["data"]
        .as_array()
        .expect("JSON envelope data records")
        .as_slice()
}

fn has_git_interlock_inspection_error(envelope: &Value) -> bool {
    records(envelope).iter().any(|record| {
        record["name"] == "git-interlock" && record["issueKind"] == "inspection-error"
    })
}

#[test]
fn stale_worktree_does_not_break_submit_journal_or_doctor() {
    let fixture = StaleWorktreeFixture::new();

    let live = fixture.root.join("live_wt");
    let stale = fixture.root.join("stale_wt");
    let locked_stale = fixture.root.join("locked_stale_wt");
    let repository =
        GitRepository::discover(&fixture.main).expect("discover stale-worktree repository");
    repository
        .worktree_add_detached(&live, head(&fixture.main))
        .expect("create live detached worktree");
    require_ok(fixture.run_sd(&live, &["init"]));
    repository
        .worktree_add_detached(&stale, head(&fixture.main))
        .expect("create stale detached worktree");
    repository
        .worktree_add_detached(&locked_stale, head(&fixture.main))
        .expect("create locked stale detached worktree");

    let git_repository =
        Repository::open(&fixture.main).expect("open git2 stale-worktree repository");
    git_repository
        .find_worktree("locked_stale_wt")
        .expect("find locked stale worktree")
        .lock(None)
        .expect("lock stale detached worktree");

    fs::remove_dir_all(&stale).expect("remove stale worktree directory");
    fs::remove_dir_all(&locked_stale).expect("remove locked stale worktree directory");

    require_ok(fixture.run_sd(&fixture.main, &["journal", "-m", "10"]));

    let before_submit = head(&fixture.main);
    fs::write(
        fixture.main.join(TRACKED),
        "changed for submit with stale worktree\n",
    )
    .expect("edit tracked stale-worktree fixture");
    require_ok(fixture.run_sd(
        &fixture.main,
        &["submit", "-d", "commit with stale worktree"],
    ));
    assert_ne!(
        head(&fixture.main),
        before_submit,
        "submit must advance HEAD in the stale-worktree fixture"
    );

    let stale_admin = worktree_admin_dir(&fixture.main, "stale_wt");
    let live_admin = worktree_admin_dir(&fixture.main, "live_wt");
    let locked_admin = worktree_admin_dir(&fixture.main, "locked_stale_wt");

    let diagnosis_output = fixture.run_sd(&fixture.main, &["doctor"]);
    assert!(
        !diagnosis_output.status.success(),
        "plain doctor must exit unsuccessfully for the prunable-git-worktree issue"
    );
    let diagnosis = envelope(diagnosis_output);
    let diagnosis_records = records(&diagnosis);
    assert!(
        diagnosis_records.iter().any(|record| {
            record["name"] == "git-worktrees"
                && record["issueKind"] == "prunable-git-worktree"
                && record["ok"] == false
                && record["path"].as_str().map(PathBuf::from).as_ref() == Some(&stale_admin)
        }),
        "doctor must diagnose the stale worktree admin directory: {diagnosis}"
    );
    assert!(
        !has_git_interlock_inspection_error(&diagnosis),
        "doctor must not emit a git-interlock inspection-error record: {diagnosis}"
    );
    assert!(
        stale_admin.is_dir(),
        "plain doctor must leave the stale worktree admin directory on disk"
    );

    let repaired = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        records(&repaired).iter().any(|record| {
            record["recordType"] == "fix"
                && record["name"] == "git-worktrees"
                && record["issueKind"] == "prunable-git-worktree"
                && record["fixStatus"] == "removed"
                && record["ok"] == true
        }),
        "doctor fix must emit a removed stale-worktree fix record: {repaired}"
    );
    assert!(
        !has_git_interlock_inspection_error(&repaired),
        "doctor fix must not emit a git-interlock inspection-error record: {repaired}"
    );
    assert!(
        !stale_admin.exists(),
        "doctor fix must remove the stale worktree admin directory"
    );
    assert!(
        live_admin.is_dir(),
        "doctor fix must preserve the live worktree admin directory"
    );
    assert!(
        locked_admin.is_dir(),
        "doctor fix must preserve the locked stale worktree admin directory"
    );

    let follow_up = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        !has_git_interlock_inspection_error(&follow_up),
        "follow-up doctor must not emit a git-interlock inspection-error record: {follow_up}"
    );
}

#[test]
fn doctor_fix_retains_prunable_worktree_owned_by_active_sidequest() {
    let fixture = StaleWorktreeFixture::new();

    let sidequest_names_before = worktree_names(&fixture.main);
    require_ok(fixture.run_sd(&fixture.main, &["sidequest", "start", "stale-sq"]));
    let sidequest_names_after = worktree_names(&fixture.main);
    let sidequest_name = sidequest_names_after
        .iter()
        .find(|name| !sidequest_names_before.contains(name))
        .or_else(|| {
            sidequest_names_after
                .iter()
                .find(|name| name.contains("stale-sq"))
        })
        .expect("find active sidequest worktree name")
        .clone();

    let git_repository =
        Repository::open(&fixture.main).expect("open sidequest fixture repository");
    let sidequest_worktree = git_repository
        .find_worktree(&sidequest_name)
        .expect("find active sidequest worktree");
    let sidequest_path = sidequest_worktree.path().to_path_buf();
    let sidequest_admin = worktree_admin_dir(&fixture.main, &sidequest_name);

    let orphan = fixture.root.join("orphan_wt");
    let repository = GitRepository::discover(&fixture.main).expect("discover sidequest repository");
    repository
        .worktree_add_detached(&orphan, head(&fixture.main))
        .expect("create orphan detached worktree");
    let orphan_admin = worktree_admin_dir(&fixture.main, "orphan_wt");

    fs::remove_dir_all(&sidequest_path).expect("remove active sidequest directory");
    fs::remove_dir_all(&orphan).expect("remove orphan worktree directory");

    let repaired = envelope(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert_eq!(
        repaired["ok"], true,
        "doctor fix envelope must succeed despite the broken-worktree sidequest record: {repaired}"
    );
    assert!(
        !has_git_interlock_inspection_error(&repaired),
        "sidequest doctor fix must not emit a git-interlock inspection-error record: {repaired}"
    );
    assert!(
        records(&repaired).iter().any(|record| {
            record["recordType"] == "fix"
                && record["name"] == "git-worktrees"
                && record["issueKind"] == "prunable-git-worktree"
                && record["fixStatus"] == "removed"
                && record["ok"] == true
                && record["path"].as_str().map(PathBuf::from).as_ref() == Some(&orphan_admin)
        }),
        "doctor fix must prune the unrelated orphan worktree: {repaired}"
    );
    assert!(
        !orphan_admin.exists(),
        "doctor fix must prune the orphan worktree admin directory"
    );
    assert!(
        sidequest_admin.is_dir(),
        "doctor fix must retain the active sidequest worktree admin directory"
    );
    assert!(records(&repaired).iter().any(|record| {
        record["name"] == "sidequest-integrity"
            && record["issueKind"] == "broken-worktree"
            && record["fixStatus"] == "retained"
            && record["ok"] == false
    }));
}

#[cfg(windows)]
#[test]
fn doctor_fix_completes_interrupted_sidequest_abandon() {
    let fixture = StaleWorktreeFixture::new();
    let started = require_ok(fixture.run_sd(
        &fixture.main,
        &["sidequest", "start", "held-root", "-s", "off"],
    ));
    let sidequest_path = PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .expect("started sidequest path"),
    );
    fs::write(sidequest_path.join("pending.txt"), "pending fixture\n")
        .expect("write sidequest pending file");
    require_ok(fixture.run_sd(&sidequest_path, &["change", "pending-work"]));
    require_ok(fixture.run_sd(
        &sidequest_path,
        &["assign", "-c", "pending-work", "pending.txt"],
    ));
    let pending_path = fixture
        .main
        .join(".sd")
        .join("worktrees")
        .join("held-root")
        .join("pending.json");
    let streams_path = fixture.main.join(".sd").join("streams.json");
    let pending = fs::read(&pending_path).expect("snapshot pending ledger");
    let streams = fs::read(&streams_path).expect("snapshot stream bindings");
    let held_root = soda_windows::cow::open_directory_locked(&sidequest_path)
        .expect("hold the sidequest root against deletion");
    let interrupted = fixture.run_sd(&fixture.main, &["sidequest", "abandon", "held-root", "-f"]);
    assert_eq!(
        interrupted.status.code(),
        Some(1),
        "abandon must be interrupted"
    );
    assert!(worktree_names(&fixture.main).is_empty());
    assert!(fs::read_dir(&sidequest_path)
        .expect("inspect the retained root")
        .next()
        .is_none());
    let held = envelope(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        records(&held).iter().any(|record| {
            record["name"] == "sidequest-integrity"
                && record["fixStatus"] == "retained"
                && record["ok"] == false
        }),
        "doctor fix must retain an occupied root: {held}"
    );
    drop(held_root);

    let diagnosis = envelope(fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        records(&diagnosis).iter().any(|record| {
            record["name"] == "sidequest-integrity" && record["issueKind"] == "broken-worktree"
        }),
        "plain doctor must report the interrupted abandon: {diagnosis}"
    );
    assert!(sidequest_path.is_dir(), "plain doctor must retain the root");

    let remaining_work = sidequest_path.join("remaining.txt");
    fs::write(&remaining_work, b"remaining work").expect("write file in the empty root");
    let nonempty = envelope(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        records(&nonempty).iter().any(|record| {
            record["name"] == "sidequest-integrity"
                && record["fixStatus"] == "retained"
                && record["ok"] == false
        }),
        "doctor fix must retain a nonempty root: {nonempty}"
    );
    assert_eq!(
        fs::read(&remaining_work).expect("preserved file"),
        b"remaining work"
    );
    fs::remove_file(remaining_work).expect("remove the test file before retry");

    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let status = output.status.code();
    let repaired = envelope(output);
    assert!(
        status == Some(0)
            && records(&repaired).iter().any(|record| {
                record["recordType"] == "fix"
                    && record["name"] == "sidequest-integrity"
                    && record["issueKind"] == "broken-worktree"
                    && record["fixStatus"] == "removed"
                    && record["ok"] == true
                    && record["path"].as_str().map(PathBuf::from).as_ref() == Some(&sidequest_path)
            }),
        "doctor fix must repair the interrupted abandon: status={status:?}, {repaired}"
    );
    let registry = soda_rs::sidequest_registry::read_global_sidequests(&fixture.home)
        .expect("read repaired sidequest registry");
    assert!(!registry.sidequests.contains_key("held-root") && !sidequest_path.exists());
    assert_eq!(
        fs::read(&pending_path).expect("retained pending ledger"),
        pending
    );
    assert_eq!(
        fs::read(&streams_path).expect("retained stream bindings"),
        streams
    );
    let follow_up = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(!records(&follow_up)
        .iter()
        .any(|record| record["name"] == "sidequest-integrity"));
}

#[cfg(windows)]
#[test]
fn doctor_fix_retains_a_sidequest_registered_outside_its_profile() {
    let fixture = StaleWorktreeFixture::new();
    let outside = fixture.root.join("outside");
    let started = require_ok(fixture.run_sd(
        &fixture.main,
        &[
            "sidequest",
            "start",
            "aliased-root",
            "-s",
            "off",
            "-r",
            outside.to_str().expect("external root path"),
        ],
    ));
    let external = PathBuf::from(started["data"][0]["path"].as_str().expect("sidequest path"));
    let held = soda_windows::cow::open_directory_locked(&external).expect("hold external root");
    let interrupted = fixture.run_sd(
        &fixture.main,
        &["sidequest", "abandon", "aliased-root", "-f"],
    );
    assert_eq!(interrupted.status.code(), Some(1));
    drop(held);
    assert!(worktree_names(&fixture.main).is_empty());

    let profile_root = fixture.home.join(".sd").join("sidequests");
    fs::create_dir_all(&profile_root).expect("create profile sidequest root");
    let alias = profile_root.join("aliased-root");
    let link = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&alias)
        .arg(&external)
        .output()
        .expect("create test junction");
    assert!(link.status.success(), "junction creation failed: {link:?}");

    let result = envelope(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let registry = soda_rs::sidequest_registry::read_global_sidequests(&fixture.home)
        .expect("inspect retained registry");
    assert!(
        external.is_dir()
            && registry.sidequests.contains_key("aliased-root")
            && records(&result).iter().any(|record| {
                record["name"] == "sidequest-integrity" && record["fixStatus"] == "retained"
            }),
        "doctor fix must not remove an external directory aliased by a profile junction: {result}"
    );
}

#[test]
fn doctor_fix_retries_when_only_the_sidequest_registry_entry_remains() {
    let fixture = StaleWorktreeFixture::new();
    let started = require_ok(fixture.run_sd(
        &fixture.main,
        &["sidequest", "start", "removed-root", "-s", "off"],
    ));
    let path = PathBuf::from(started["data"][0]["path"].as_str().expect("sidequest path"));
    // Reproduce a stop after native cleanup but before the registry write.
    GitRepository::discover(&fixture.main)
        .expect("discover origin")
        .worktree_remove_force(&path)
        .expect("remove the native worktree only");
    assert!(!path.exists() && worktree_names(&fixture.main).is_empty());

    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let status = output.status.code();
    let repaired = envelope(output);
    let registry = soda_rs::sidequest_registry::read_global_sidequests(&fixture.home)
        .expect("inspect repaired registry");
    assert!(
        status == Some(0)
            && !registry.sidequests.contains_key("removed-root")
            && records(&repaired).iter().any(|record| {
                record["name"] == "sidequest-integrity" && record["fixStatus"] == "removed"
            }),
        "doctor fix must clear the registry after the directory is already removed: {repaired}"
    );
}

#[cfg(windows)]
#[test]
fn sidequest_abandon_resumes_after_worktree_directory_handle_is_released() {
    let fixture = StaleWorktreeFixture::new();
    let started = require_ok(fixture.run_sd(
        &fixture.main,
        &["sidequest", "start", "held-root", "-s", "off"],
    ));
    let sidequest_path = PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .expect("started sidequest path"),
    );
    let held_root = soda_windows::cow::open_directory_locked(&sidequest_path)
        .expect("hold the sidequest root against deletion");

    let first =
        envelope(fixture.run_sd(&fixture.main, &["sidequest", "abandon", "held-root", "-f"]));
    let remaining_entries = fs::read_dir(&sidequest_path)
        .expect("inspect the retained sidequest directory")
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()
        .expect("enumerate retained sidequest entries");
    let remaining_worktrees = worktree_names(&fixture.main);
    let while_held = fixture.run_sd(&fixture.main, &["sidequest", "abandon", "held-root", "-f"]);
    let retained = soda_rs::sidequest_registry::read_global_sidequests(&fixture.home)
        .expect("read retained sidequest registration");
    drop(held_root);

    let retried = fixture.run_sd(&fixture.main, &["sidequest", "abandon", "held-root", "-f"]);
    let retried_status = retried.status.code();
    let retried_envelope = envelope(retried);
    assert_eq!(
        (retried_status, &retried_envelope["data"]["status"]),
        (Some(0), &serde_json::json!("abandoned")),
        "abandon must resume after release; first={first}; remaining entries={remaining_entries:?}; remaining worktrees={remaining_worktrees:?}; retry={retried_envelope}"
    );
    assert_eq!(
        (
            while_held.status.code(),
            retained.sidequests["held-root"].state.as_str()
        ),
        (Some(1), "active"),
        "a still-held root must remain an active sidequest"
    );
}
