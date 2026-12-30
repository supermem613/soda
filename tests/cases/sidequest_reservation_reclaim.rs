use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Barrier};

use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::{sidequest_fold, sidequest_registry, sidequest_start};
use uuid::Uuid;

struct SidequestFixture {
    root: PathBuf,
    repo_a: PathBuf,
    repo_b: PathBuf,
    home: PathBuf,
    outside: PathBuf,
}

impl SidequestFixture {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("soda-sq-w3-{label}-{}", Uuid::new_v4()));
        let repo_a = root.join("repo-a");
        let repo_b = root.join("repo-b");
        let home = root.join("home");
        let outside = root.join("outside");
        fs::create_dir_all(&home).expect("create isolated home");
        fs::create_dir_all(&outside).expect("create outside dir");
        init_soda_repo(&repo_a, &home);
        init_soda_repo(&repo_b, &home);
        Self {
            root,
            repo_a,
            repo_b,
            home,
            outside,
        }
    }

    fn cli_json(&self, cwd: &Path, args: &[&str]) -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(cwd)
            .arg("-g")
            .arg(format!("profile.home={}", self.home.display()))
            .args(args)
            .output()
            .expect("spawn sd binary");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout ({error}): stdout={stdout:?} stderr={:?}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap_or(-1), parsed)
    }
}

impl Drop for SidequestFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn init_soda_repo(repo_dir: &Path, home: &Path) {
    fs::create_dir_all(repo_dir).expect("create repo directory");
    let mut options = RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = Repository::init_opts(repo_dir, &options).expect("initialize repo");
    {
        let mut config = repository.config().expect("open repo config");
        config
            .set_str("user.name", "Soda Test")
            .expect("configure author name");
        config
            .set_str("user.email", "soda-test@example.invalid")
            .expect("configure author email");
        config
            .set_bool("core.autocrlf", false)
            .expect("configure autocrlf");
    }
    fs::write(repo_dir.join("README.md"), b"initial\n").expect("write README");
    let mut index = repository.index().expect("open index");
    index
        .add_all(["*"], IndexAddOption::DEFAULT, None)
        .expect("stage README");
    index.write().expect("write index");
    let tree_id = index.write_tree().expect("write tree");
    let tree = repository.find_tree(tree_id).expect("find tree");
    let sig = Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
    repository
        .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
        .expect("initial commit");
    drop(tree);
    drop(index);
    drop(repository);

    let init_out = Command::new(env!("CARGO_BIN_EXE_sd"))
        .current_dir(repo_dir)
        .arg("-g")
        .arg(format!("profile.home={}", home.display()))
        .arg("init")
        .output()
        .expect("spawn sd init");
    assert_eq!(
        init_out.status.code(),
        Some(0),
        "sd init failed: {}",
        String::from_utf8_lossy(&init_out.stdout)
    );
}

#[test]
fn sidequest_start_concurrent_same_name_reserves_once_and_assigns_entry_id() {
    let fixture = SidequestFixture::new("concurrent-start");
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for root_suffix in ["root-one", "root-two"] {
        let repo = fixture.repo_a.clone();
        let home = fixture.home.clone();
        let custom_root = fixture.root.join(root_suffix);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let args = vec![
                "start".to_owned(),
                "shared-sq".to_owned(),
                "-s".to_owned(),
                "off".to_owned(),
                "-l".to_owned(),
                custom_root.to_string_lossy().into_owned(),
            ];
            barrier.wait();
            sidequest_start::run(&args, &repo, &home)
        }));
    }

    let mut successes = 0usize;
    let mut failures = 0usize;
    for handle in handles {
        match handle.join().expect("join start thread") {
            Ok(_) => successes += 1,
            Err(_) => failures += 1,
        }
    }
    assert_eq!(successes, 1, "exactly one concurrent start must succeed");
    assert_eq!(failures, 1, "the losing concurrent start must fail");

    let registry =
        sidequest_registry::read_global_sidequests(&fixture.home).expect("read registry");
    let entry = registry
        .sidequests
        .get("shared-sq")
        .expect("winning entry present");
    assert_eq!(entry.state, "active");
    let raw_registry =
        fs::read_to_string(sidequest_registry::registry_path(&fixture.home)).expect("read json");
    let parsed: Value = serde_json::from_str(&raw_registry).expect("parse json");
    let entry_id = parsed["sidequests"]["shared-sq"]["entryId"]
        .as_str()
        .expect("persisted sidequest entry must record an immutable entryId");
    assert!(!entry_id.is_empty());

    // The losing root must not contain an orphaned worktree directory.
    let root_one_child = fixture.root.join("root-one").join("shared-sq");
    let root_two_child = fixture.root.join("root-two").join("shared-sq");
    let existing_count =
        usize::from(root_one_child.exists()) + usize::from(root_two_child.exists());
    assert_eq!(
        existing_count, 1,
        "only the winning sidequest worktree may exist on disk"
    );
}

fn finish_from_inside(fixture: &SidequestFixture, mode: &str) -> (PathBuf, Value) {
    let (code, started) = fixture.cli_json(
        &fixture.repo_a,
        &[
            "-g",
            &format!("sidequest.integrationMode={mode}"),
            "sidequest",
            "start",
            "husk-sq",
            "-s",
            "off",
        ],
    );
    assert_eq!(code, 0, "start husk-sq: {started}");
    let husk_path = PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .expect("husk path string"),
    );
    assert!(husk_path.join(".git").is_file());

    // Add a commit inside the sidequest so finish folds real work.
    fs::write(husk_path.join("work.txt"), b"done\n").expect("write work.txt");
    let (submit_code, submit_out) = fixture.cli_json(&husk_path, &["submit", "-d", "husk work"]);
    assert_eq!(submit_code, 0, "submit in husk-sq: {submit_out}");

    // Finish from inside the sidequest directory to produce an orphaned finish husk.
    let finished = sidequest_fold::run(
        &["finish".to_owned(), "husk-sq".to_owned()],
        Some(&husk_path),
        &fixture.home,
    )
    .expect("finish from inside");
    assert_eq!(finished[0]["cleanup"], "orphaned", "{finished}");
    assert!(
        husk_path.exists() && husk_path.join(".git").is_file(),
        "finish-from-inside must leave a hollowed .git husk"
    );
    (husk_path, finished)
}

#[test]
fn sidequest_reclaim_keeps_the_landed_range_after_removing_a_rebase_husk() {
    let fixture = SidequestFixture::new("rebase-husk");
    let (husk_path, finished) = finish_from_inside(&fixture, "rebase");
    let (code, reclaimed) = fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim", "husk-sq"]);
    assert_eq!(code, 0, "{reclaimed}");
    assert_eq!(reclaimed["data"][0]["status"], "removed");
    assert!(!husk_path.exists());

    let (code, review) = fixture.cli_json(&fixture.repo_a, &["sidequest", "review", "husk-sq"]);
    assert_eq!(code, 0, "{review}");
    let row = &review["data"][0];
    assert_eq!(row["status"], "finished");
    assert_eq!(row["phase"], "pruned");
    assert_eq!(row["before"], finished[0]["receipt"]["before"]);
    assert_eq!(row["after"], finished[0]["commit"]);
    assert_eq!(
        row["reviewCommands"],
        finished[0]["receipt"]["reviewCommands"]
    );
}

#[test]
fn sidequest_reclaim_named_removes_finish_husk_and_skips_active_or_foreign() {
    let fixture = SidequestFixture::new("named-husk");
    let (husk_path, _) = finish_from_inside(&fixture, "merge");

    // Start an active sidequest in repo A and an orphaned sidequest in repo B.
    let (code, active_started) = fixture.cli_json(
        &fixture.repo_a,
        &["sidequest", "start", "active-sq", "-s", "off"],
    );
    assert_eq!(code, 0, "start active-sq: {active_started}");
    let active_path = PathBuf::from(active_started["data"][0]["path"].as_str().expect("path"));

    let (code, foreign_started) = fixture.cli_json(
        &fixture.repo_b,
        &["sidequest", "start", "foreign-sq", "-s", "off"],
    );
    assert_eq!(code, 0, "start foreign-sq: {foreign_started}");
    let (close_code, close_out) =
        fixture.cli_json(&fixture.repo_b, &["sidequest", "close", "foreign-sq"]);
    assert_eq!(close_code, 0, "close foreign-sq: {close_out}");

    // Named reclaim on active entry reports skipped and leaves it intact.
    let (code, skipped_active) =
        fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim", "active-sq"]);
    assert_eq!(code, 0, "reclaim active-sq: {skipped_active}");
    assert_eq!(skipped_active["ok"], true);
    assert_eq!(skipped_active["data"][0]["name"], "active-sq");
    assert_eq!(skipped_active["data"][0]["status"], "skipped");
    assert!(active_path.exists());

    // Named reclaim on foreign-repo orphan from repo A reports skipped and leaves it intact.
    let (code, skipped_foreign) =
        fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim", "foreign-sq"]);
    assert_eq!(code, 0, "reclaim foreign-sq: {skipped_foreign}");
    assert_eq!(skipped_foreign["ok"], true);
    assert_eq!(skipped_foreign["data"][0]["name"], "foreign-sq");
    assert_eq!(skipped_foreign["data"][0]["status"], "skipped");

    // Named reclaim on unknown entry reports skipped.
    let (code, skipped_unknown) =
        fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim", "no-such-sq"]);
    assert_eq!(code, 0, "reclaim unknown: {skipped_unknown}");
    assert_eq!(skipped_unknown["data"][0]["name"], "no-such-sq");
    assert_eq!(skipped_unknown["data"][0]["status"], "skipped");

    // Named reclaim on the verified finish husk removes the directory and registry row.
    let (code, reclaimed) = fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim", "husk-sq"]);
    assert_eq!(code, 0, "reclaim husk-sq: {reclaimed}");
    assert_eq!(reclaimed["ok"], true);
    assert_eq!(reclaimed["data"][0]["name"], "husk-sq");
    assert_eq!(reclaimed["data"][0]["status"], "removed");
    assert!(!husk_path.exists(), "finish husk directory must be removed");

    let registry =
        sidequest_registry::read_global_sidequests(&fixture.home).expect("read registry");
    assert!(!registry.sidequests.contains_key("husk-sq"));
    assert!(registry.sidequests.contains_key("active-sq"));
    assert!(registry.sidequests.contains_key("foreign-sq"));
}

#[test]
fn sidequest_reclaim_batch_respects_scope_and_ignores_unregistered_strays() {
    let fixture = SidequestFixture::new("batch-scope");

    let (code, sq_a) = fixture.cli_json(
        &fixture.repo_a,
        &["sidequest", "start", "orphan-a", "-s", "off"],
    );
    assert_eq!(code, 0, "start orphan-a: {sq_a}");
    let path_a = PathBuf::from(sq_a["data"][0]["path"].as_str().expect("path_a"));

    let (code, sq_b) = fixture.cli_json(
        &fixture.repo_b,
        &["sidequest", "start", "orphan-b", "-s", "off"],
    );
    assert_eq!(code, 0, "start orphan-b: {sq_b}");
    let path_b = PathBuf::from(sq_b["data"][0]["path"].as_str().expect("path_b"));

    // Mark both orphaned.
    assert_eq!(
        fixture
            .cli_json(&fixture.repo_a, &["sidequest", "close", "orphan-a"])
            .0,
        0
    );
    assert_eq!(
        fixture
            .cli_json(&fixture.repo_b, &["sidequest", "close", "orphan-b"])
            .0,
        0
    );

    // Create an unregistered stray directory under the global sidequests root.
    let stray = sidequest_registry::sidequests_root(&fixture.home).join("unregistered-stray");
    fs::create_dir_all(&stray).expect("create stray dir");
    fs::write(stray.join("keep.txt"), b"keep\n").expect("write stray marker");

    // Batch reclaim inside repo A removes ONLY orphan-a, leaving orphan-b and stray untouched.
    let (code, reclaimed_a) = fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim"]);
    assert_eq!(code, 0, "batch reclaim repo A: {reclaimed_a}");
    assert_eq!(reclaimed_a["ok"], true);
    let items = reclaimed_a["data"].as_array().expect("data array");
    assert_eq!(items.len(), 1, "expected only repo-a orphan: {reclaimed_a}");
    assert_eq!(items[0]["name"], "orphan-a");
    assert_eq!(items[0]["status"], "removed");
    assert!(!path_a.exists());
    assert!(path_b.exists(), "repo-b orphan must remain untouched");
    assert!(stray.exists(), "unregistered stray must never be touched");

    // Batch reclaim OUTSIDE any repo reclaims remaining registered orphan-b across all repos.
    let (code, reclaimed_global) = fixture.cli_json(&fixture.outside, &["sidequest", "reclaim"]);
    assert_eq!(code, 0, "batch reclaim outside repo: {reclaimed_global}");
    assert_eq!(reclaimed_global["ok"], true);
    let global_items = reclaimed_global["data"].as_array().expect("data array");
    assert_eq!(global_items.len(), 1, "{reclaimed_global}");
    assert_eq!(global_items[0]["name"], "orphan-b");
    assert_eq!(global_items[0]["status"], "removed");
    assert!(!path_b.exists());
    assert!(stray.exists(), "unregistered stray must still exist");
}

#[test]
fn sidequest_reclaim_retains_unverified_directory_and_exits_nonzero() {
    let fixture = SidequestFixture::new("retain-unverified");

    let (code, started) = fixture.cli_json(
        &fixture.repo_a,
        &["sidequest", "start", "reused-sq", "-s", "off"],
    );
    assert_eq!(code, 0, "start reused-sq: {started}");
    let sq_path = PathBuf::from(started["data"][0]["path"].as_str().expect("path"));
    assert_eq!(
        fixture
            .cli_json(&fixture.repo_a, &["sidequest", "close", "reused-sq"])
            .0,
        0
    );

    // Replace the worktree directory with an unrelated plain directory (no valid .git worktree pointer).
    fs::remove_dir_all(&sq_path).expect("remove original worktree");
    fs::create_dir_all(&sq_path).expect("recreate plain directory");
    fs::write(sq_path.join("important.txt"), b"user data\n").expect("write user data");

    // Reclaim must REFUSE to delete the unverified directory, retain it, keep registry row, and exit 1.
    let (code, retained) =
        fixture.cli_json(&fixture.repo_a, &["sidequest", "reclaim", "reused-sq"]);
    assert_eq!(code, 1, "retained reclaim must exit non-zero: {retained}");
    assert_eq!(retained["ok"], false, "{retained}");
    assert_eq!(retained["detail"]["command"], "sidequest", "{retained}");
    let results = retained["detail"]["results"]
        .as_array()
        .expect("detail.results array");
    assert_eq!(results.len(), 1, "{retained}");
    assert_eq!(results[0]["name"], "reused-sq");
    assert_eq!(results[0]["status"], "retained");
    assert!(
        results[0]["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "retained item must include a reason: {retained}"
    );
    assert!(
        sq_path.join("important.txt").exists(),
        "unverified directory contents must never be deleted"
    );
    let registry =
        sidequest_registry::read_global_sidequests(&fixture.home).expect("read registry");
    assert!(
        registry.sidequests.contains_key("reused-sq"),
        "retained orphan must remain registered for manual review"
    );
}
