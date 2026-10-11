use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature, Status};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use uuid::Uuid;

const TRACKED: &str = "tracked.json";
const CONTENT: &[u8] = b"{\n  \"setting\": true\n}\n";

struct DoctorRepo {
    root: PathBuf,
    main: PathBuf,
    home: PathBuf,
}

impl DoctorRepo {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("soda-doctor-repairs-{}", Uuid::new_v4()));
        let main = root.join("main");
        let home = root.join("home");
        fs::create_dir_all(&home).expect("create isolated doctor home");
        fs::write(home.join("empty.gitconfig"), "").expect("write isolated Git config");
        let repository =
            Repository::init_opts(&main, RepositoryInitOptions::new().initial_head("main"))
                .expect("initialize doctor repository");
        repository
            .config()
            .expect("open doctor Git config")
            .set_bool("core.autocrlf", true)
            .expect("set measured autocrlf policy");
        fs::write(main.join(".gitattributes"), "* text=auto eol=lf\n")
            .expect("write measured text attributes");
        fs::write(main.join(TRACKED), CONTENT).expect("write tracked fixture");
        fs::write(main.join("real-edit.txt"), "original\n").expect("write real-edit fixture");
        let mut index = repository.index().expect("open fixture index");
        index
            .add_all(["*"], IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        index.write().expect("persist fixture index");
        let tree = repository
            .find_tree(index.write_tree().expect("write fixture tree"))
            .expect("read fixture tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("fixture signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
            .expect("commit fixture");
        let fixture = Self { root, main, home };
        fixture.adopt(&fixture.main);
        fixture
    }

    fn run_sd(&self, cwd: &Path, args: &[&str]) -> Output {
        let config = self.home.join("empty.gitconfig");
        Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_SYSTEM", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()
            .expect("invoke doctor fixture CLI")
    }

    fn adopt(&self, cwd: &Path) {
        require_ok(self.run_sd(cwd, &["init"]));
        // Keep metadata spelling consistent so unrelated repair cannot consume the exclude finding.
        let meta_path = self.main.join(".sd").join("meta.json");
        let mut meta: Value =
            serde_json::from_slice(&fs::read(&meta_path).expect("read fixture metadata"))
                .expect("parse fixture metadata");
        meta["repoPath"] = json!(cwd);
        fs::write(
            meta_path,
            serde_json::to_vec(&meta).expect("serialize fixture metadata"),
        )
        .expect("write consistent fixture metadata");
    }

    fn linked_worktree(&self) -> PathBuf {
        let linked = self.root.join("linked");
        let repository = GitRepository::discover(&self.main).expect("discover fixture repository");
        repository
            .worktree_add_detached(&linked, head(&self.main))
            .expect("create disposable linked worktree");
        self.adopt(&linked);
        linked
    }

    fn seed_phantom(&self) {
        let repository = Repository::open(&self.main).expect("open phantom repository");
        let crlf = std::str::from_utf8(CONTENT)
            .expect("fixture is UTF-8")
            .replace('\n', "\r\n");
        fs::write(self.main.join(TRACKED), &crlf).expect("write CRLF checkout form");
        let mut index = repository.index().expect("open phantom index");
        index
            .add_path(Path::new(TRACKED))
            .expect("cache CRLF worktree stat with normalized blob");
        index.write().expect("persist CRLF index stat");
        let entry = index
            .get_path(Path::new(TRACKED), 0)
            .expect("read cached phantom entry");
        assert_eq!(entry.file_size as usize, crlf.len());
        assert_eq!(
            entry.id,
            repository
                .head()
                .expect("fixture HEAD")
                .peel_to_tree()
                .expect("fixture HEAD tree")
                .get_path(Path::new(TRACKED))
                .expect("tracked HEAD entry")
                .id(),
            "CRLF indexing must preserve the HEAD blob"
        );
        fs::write(self.main.join(TRACKED), CONTENT)
            .expect("restore byte-identical LF HEAD content");
        assert_eq!(
            repository
                .status_file(Path::new(TRACKED))
                .expect("read seeded phantom status"),
            Status::WT_MODIFIED,
            "fixture must reproduce stale CRLF-sized index stats"
        );
    }
}

impl Drop for DoctorRepo {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!(
                "doctor fixture cleanup failed at {}: {error}",
                self.root.display()
            );
        }
    }
}

fn envelope(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "parse fixture CLI JSON: {error}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn require_ok(output: Output) -> Value {
    let result = envelope(&output);
    assert!(
        output.status.success(),
        "CLI command must succeed: {result}"
    );
    assert_eq!(result["ok"], true, "CLI must report success: {result}");
    result
}

fn head(path: &Path) -> Oid {
    Repository::open(path)
        .expect("open HEAD repository")
        .head()
        .expect("read HEAD")
        .target()
        .expect("HEAD target")
}

#[test]
fn doctor_fix_unstages_changes_without_changing_worktree_or_changelists() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open unstage fixture");
    fs::write(fixture.main.join(TRACKED), b"staged edit\n").expect("write staged edit");
    fs::write(fixture.main.join("added.txt"), b"staged addition\n").expect("write addition");
    let mut index = repository.index().expect("read index");
    index.add_path(Path::new(TRACKED)).expect("stage edit");
    index
        .add_path(Path::new("added.txt"))
        .expect("stage addition");
    index
        .remove_path(Path::new("real-edit.txt"))
        .expect("stage deletion");
    index.write().expect("persist staging");
    fs::write(fixture.main.join(TRACKED), b"later worktree edit\n").expect("write partial edit");
    fs::remove_file(fixture.main.join("real-edit.txt")).expect("delete worktree file");
    let opened_before = require_ok(fixture.run_sd(&fixture.main, &["opened"]));
    let index_before = fs::read(repository.path().join("index")).expect("save staged index");
    let head_before = head(&fixture.main);

    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let records = fixed["data"].as_array().expect("repair records");
    for path in [TRACKED, "added.txt", "real-edit.txt"] {
        let record = records
            .iter()
            .find(|record| {
                record["name"] == "git-index-staged"
                    && record["path"] == json!(fixture.main.join(path))
            })
            .expect("each staged path has a repair record");
        assert_eq!(record["recordType"], "fix");
        assert_eq!(record["fixStatus"], "unstaged");
        let backup = record["backupPath"]
            .as_str()
            .expect("original index backup path");
        assert_eq!(fs::read(backup).expect("read index backup"), index_before);
    }
    let repaired = Repository::open(&fixture.main).expect("read repaired repository");
    assert_eq!(
        repaired
            .index()
            .expect("repaired index")
            .write_tree()
            .expect("index tree"),
        repaired
            .head()
            .expect("HEAD")
            .peel_to_tree()
            .expect("HEAD tree")
            .id()
    );
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("partial worktree"),
        b"later worktree edit\n"
    );
    assert_eq!(
        fs::read(fixture.main.join("added.txt")).expect("addition"),
        b"staged addition\n"
    );
    assert_eq!(
        repaired
            .status_file(Path::new("real-edit.txt"))
            .expect("deletion status"),
        Status::WT_DELETED
    );
    let opened_after = require_ok(fixture.run_sd(&fixture.main, &["opened"]));
    assert_eq!(
        opened_after["data"]["changelists"],
        opened_before["data"]["changelists"]
    );
    assert_eq!(head(&fixture.main), head_before);
}

#[test]
fn doctor_fix_unstages_an_unborn_index_and_preserves_files() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("unborn fixture");
    repository
        .find_reference("refs/heads/main")
        .expect("branch")
        .delete()
        .expect("make HEAD unborn");
    let index_before = fs::read(repository.path().join("index")).expect("staged unborn index");
    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let record = fixed["data"]
        .as_array()
        .expect("repairs")
        .iter()
        .find(|record| record["name"] == "git-index-staged")
        .expect("unborn staging repair");
    assert_eq!(record["fixStatus"], "unstaged");
    assert_eq!(
        fs::read(record["backupPath"].as_str().expect("backup path")).expect("backup"),
        index_before
    );
    let repaired = Repository::open(&fixture.main).expect("repaired unborn repository");
    assert_eq!(repaired.index().expect("index").len(), 0);
    assert_eq!(
        repaired
            .status_file(Path::new(TRACKED))
            .expect("worktree status"),
        Status::WT_NEW
    );
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("retained file"),
        CONTENT
    );
}

#[test]
fn doctor_uses_configured_index_lock_age_and_scope_precedence() {
    let fixture = DoctorRepo::new();
    let key = "doctor.indexLockStaleHours";
    let default = require_ok(fixture.run_sd(&fixture.main, &["config", "get", key]));
    assert_eq!(default["data"][0]["value"], "24");
    require_ok(fixture.run_sd(&fixture.main, &["config", "set", key, "48", "-p"]));
    require_ok(fixture.run_sd(&fixture.main, &["config", "set", key, "1"]));
    let listed = require_ok(fixture.run_sd(&fixture.main, &["config", "list"]));
    assert!(listed["data"]
        .as_array()
        .expect("config entries")
        .iter()
        .any(|entry| entry["key"] == key && entry["value"] == "1"));

    let repository = Repository::open(&fixture.main).expect("repository");
    let lock = repository.path().join("index.lock");
    fs::write(&lock, b"configured lock").expect("create lock");
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 60);
    fs::OpenOptions::new()
        .write(true)
        .open(&lock)
        .expect("open lock")
        .set_times(fs::FileTimes::new().set_modified(modified))
        .expect("age lock");
    require_ok(fixture.run_sd(&fixture.main, &["config", "unset", key]));
    let retained = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let issue = retained["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("lock issue");
    assert_eq!(issue["issueKind"], "index-lock");
    assert!(issue["detail"].as_str().expect("detail").contains("48h"));
    assert_eq!(fs::read(&lock).expect("retained lock"), b"configured lock");

    require_ok(fixture.run_sd(&fixture.main, &["config", "set", key, "1"]));
    let inspected = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    let issue = inspected["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("stale issue");
    assert_eq!(issue["issueKind"], "stale-index-lock");
    assert!(issue["detail"].as_str().expect("detail").contains("1h"));
    assert_eq!(
        fs::read(&lock).expect("inspection retained lock"),
        b"configured lock"
    );
    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let removed = fixed["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("lock repair");
    assert_eq!(removed["fixStatus"], "removed");
    assert!(removed["detail"].as_str().expect("detail").contains("1h"));
    assert_eq!(
        Repository::open(&fixture.main)
            .expect("reopen")
            .status_file(Path::new(TRACKED))
            .expect("status"),
        Status::CURRENT
    );
    require_ok(fixture.run_sd(&fixture.main, &["config", "unset", key]));
    require_ok(fixture.run_sd(&fixture.main, &["config", "unset", key, "-p"]));
    let restored = require_ok(fixture.run_sd(&fixture.main, &["config", "get", key]));
    assert_eq!(restored["data"][0]["value"], "24");
}

#[test]
fn doctor_index_lock_age_config_rejects_invalid_values() {
    let fixture = DoctorRepo::new();
    let key = "doctor.indexLockStaleHours";
    for value in ["0", "1.5", "abc", "18446744073709551615"] {
        let output = fixture.run_sd(&fixture.main, &["config", "set", key, value]);
        assert!(!output.status.success(), "accepted {value}");
        let result = envelope(&output);
        assert!(result["error"]
            .as_str()
            .expect("error")
            .contains("positive whole number"));
        let retained = require_ok(fixture.run_sd(&fixture.main, &["config", "get", key]));
        assert_eq!(retained["data"][0]["value"], "24");
    }
    let repository = Repository::open(&fixture.main).expect("repository");
    let lock = repository.path().join("index.lock");
    fs::write(&lock, b"old lock").expect("lock");
    fs::OpenOptions::new()
        .write(true)
        .open(&lock)
        .expect("open lock")
        .set_times(fs::FileTimes::new().set_modified(
            std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 60 * 60),
        ))
        .expect("age lock");
    fs::write(
        fixture.main.join(".sd").join("config.json"),
        serde_json::to_vec(&json!({"version": 1, "doctor": {"indexLockStaleHours": "0"}}))
            .expect("serialize config"),
    )
    .expect("invalid manual config");
    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    assert!(!output.status.success());
    let result = envelope(&output);
    assert!(serde_json::to_string(&result)
        .expect("output")
        .contains(key));
    assert_eq!(fs::read(&lock).expect("retained lock"), b"old lock");
}

#[test]
fn doctor_reports_and_removes_day_old_index_locks_before_unstaging() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("repository");
    fs::write(fixture.main.join(TRACKED), b"staged content\n").expect("edit");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(TRACKED)).expect("stage");
    index.write().expect("persist");
    let index_before = fs::read(repository.path().join("index")).expect("snapshot index");
    let lock_path = repository.path().join("index.lock");
    fs::write(&lock_path, b"old lock").expect("create old lock");
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 60 * 60);
    fs::OpenOptions::new()
        .write(true)
        .open(&lock_path)
        .expect("open lock")
        .set_times(fs::FileTimes::new().set_modified(modified))
        .expect("age lock");

    let inspected = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    let issue = inspected["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("old lock issue");
    assert_eq!(issue["issueKind"], "stale-index-lock");
    assert_eq!(issue["path"], json!(lock_path));
    assert_eq!(
        fs::read(&lock_path).expect("inspection retained lock"),
        b"old lock"
    );
    assert_eq!(
        fs::read(repository.path().join("index")).expect("inspection retained index"),
        index_before
    );

    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let removed = fixed["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("lock repair");
    assert_eq!(removed["fixStatus"], "removed");
    assert_eq!(removed["ok"], true);
    let staged = fixed["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-staged")
        .expect("index repair");
    assert_eq!(staged["fixStatus"], "unstaged");
    assert_eq!(
        fs::read(staged["backupPath"].as_str().expect("backup path")).expect("backup"),
        index_before
    );
    assert_eq!(
        Repository::open(&fixture.main)
            .expect("reopen")
            .status_file(Path::new(TRACKED))
            .expect("status"),
        git2::Status::WT_MODIFIED
    );
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("worktree"),
        b"staged content\n"
    );
}

#[test]
fn doctor_removes_only_the_current_linked_worktrees_old_lock() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    let main_repository = Repository::open(&fixture.main).expect("main");
    let linked_repository = Repository::open(&linked).expect("linked");
    let main_lock = main_repository.path().join("index.lock");
    let linked_lock = linked_repository.path().join("index.lock");
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 60 * 60);
    for lock in [&main_lock, &linked_lock] {
        fs::write(lock, b"old lock").expect("create lock");
        fs::OpenOptions::new()
            .write(true)
            .open(lock)
            .expect("open lock")
            .set_times(fs::FileTimes::new().set_modified(modified))
            .expect("age lock");
    }
    let fixed = require_ok(fixture.run_sd(&linked, &["doctor", "fix"]));
    let removed = fixed["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("linked lock repair");
    assert_eq!(removed["path"], json!(linked_lock));
    assert_eq!(removed["fixStatus"], "removed");
    assert_eq!(
        fs::read(&main_lock).expect("main lock retained"),
        b"old lock"
    );
    assert_eq!(
        Repository::open(&linked)
            .expect("reopen")
            .status_file(Path::new(TRACKED))
            .expect("status"),
        git2::Status::CURRENT
    );
}

#[test]
fn doctor_fix_retains_future_dated_index_locks() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("repository");
    let lock = repository.path().join("index.lock");
    fs::write(&lock, b"future lock").expect("create lock");
    let modified = std::time::SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60);
    fs::OpenOptions::new()
        .write(true)
        .open(&lock)
        .expect("open lock")
        .set_times(fs::FileTimes::new().set_modified(modified))
        .expect("future lock");
    let result = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let issue = result["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("future lock issue");
    assert_eq!(issue["issueKind"], "index-lock");
    assert_eq!(issue["ok"], false);
    assert_eq!(
        fs::read(&lock).expect("retained future lock"),
        b"future lock"
    );
}

#[test]
fn doctor_fix_retains_nonregular_index_lock_entries() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("repository");
    let lock = repository.path().join("index.lock");
    fs::create_dir(&lock).expect("create directory at lock path");
    fs::write(lock.join("sentinel"), b"retained").expect("write sentinel");
    let result = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let issue = result["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("nonregular issue");
    assert_eq!(issue["issueKind"], "unsupported-index-lock");
    assert_eq!(
        fs::read(lock.join("sentinel")).expect("retained sentinel"),
        b"retained"
    );
}

#[test]
fn doctor_fix_respects_an_existing_git_index_lock() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("locked fixture");
    fs::write(fixture.main.join(TRACKED), b"staged content\n").expect("edit");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(TRACKED)).expect("stage");
    index.write().expect("persist");
    let before = fs::read(repository.path().join("index")).expect("index bytes");
    let lock_path = repository.path().join("index.lock");
    fs::write(&lock_path, b"other Git writer\n").expect("other writer lock");
    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    assert_eq!(output.status.code(), Some(1));
    let result = envelope(&output);
    let lock_issue = result["data"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["name"] == "git-index-lock")
        .expect("fresh lock issue");
    assert_eq!(lock_issue["issueKind"], "index-lock");
    assert!(
        result["data"]
            .as_array()
            .expect("issues")
            .iter()
            .any(|record| record["name"] == "git-index-staged"
                && record["ok"] == false
                && record["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("index.lock"))),
        "doctor must report the blocked index writer: {result}"
    );
    assert_eq!(
        fs::read(&lock_path).expect("owned external lock"),
        b"other Git writer\n"
    );
    assert_eq!(
        fs::read(repository.path().join("index")).expect("retained index"),
        before
    );
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("worktree"),
        b"staged content\n"
    );
}

#[test]
fn doctor_fix_unstages_only_the_current_linked_worktree() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    let main = Repository::open(&fixture.main).expect("main repository");
    let repository = Repository::open(&linked).expect("linked repository");
    for (root, repository) in [(&fixture.main, &main), (&linked, &repository)] {
        fs::write(root.join(TRACKED), b"local staged content\n").expect("edit");
        let mut index = repository.index().expect("index");
        index.add_path(Path::new(TRACKED)).expect("stage");
        index.write().expect("persist staging");
    }
    let main_before = fs::read(main.path().join("index")).expect("main staging");
    let linked_before = fs::read(repository.path().join("index")).expect("linked staging");
    let fixed = require_ok(fixture.run_sd(&linked, &["doctor", "fix"]));
    let record = fixed["data"]
        .as_array()
        .expect("repairs")
        .iter()
        .find(|record| record["name"] == "git-index-staged")
        .expect("linked repair");
    assert_eq!(
        fs::read(record["backupPath"].as_str().expect("backup")).expect("backup"),
        linked_before
    );
    let repaired = Repository::open(&linked).expect("repaired linked repository");
    assert_eq!(
        repaired
            .index()
            .expect("index")
            .write_tree()
            .expect("index tree"),
        repaired
            .head()
            .expect("HEAD")
            .peel_to_tree()
            .expect("HEAD tree")
            .id()
    );
    assert_eq!(
        fs::read(main.path().join("index")).expect("main index unchanged"),
        main_before
    );
    assert_eq!(
        fs::read(linked.join(TRACKED)).expect("linked worktree"),
        b"local staged content\n"
    );
}

#[test]
fn staged_index_diagnostics_preserve_snapshots_during_inspection() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open staged diagnostic fixture");
    fs::write(fixture.main.join(TRACKED), b"{\"staged\":true}\n").expect("write full staged edit");
    fs::write(fixture.main.join("real-edit.txt"), b"staged snapshot\n")
        .expect("write partial staged edit");
    let mut index = repository.index().expect("read diagnostic index");
    index.add_path(Path::new(TRACKED)).expect("stage full edit");
    index
        .add_path(Path::new("real-edit.txt"))
        .expect("stage partial edit");
    index.write().expect("persist staged snapshots");
    fs::write(fixture.main.join("real-edit.txt"), b"original\n")
        .expect("restore worktree while retaining index-only snapshot");
    let index_path = repository.path().join("index");
    let index_before = fs::read(&index_path).expect("save staged index");
    let head_before = head(&fixture.main);

    for command in ["doctor", "status"] {
        let result = envelope(&fixture.run_sd(&fixture.main, &[command]));
        if command == "doctor" {
            let records = result["data"].as_array().expect("doctor records");
            for (path, state) in [
                (TRACKED, "staged"),
                ("real-edit.txt", "staged-and-worktree"),
            ] {
                let record = records
                    .iter()
                    .find(|record| {
                        record["name"] == "git-index-staged"
                            && record["path"] == json!(fixture.main.join(path))
                    })
                    .expect("doctor must report each staged path");
                assert_eq!(record["issueKind"], state);
                assert_eq!(record["action"], "run `sd doctor fix` to back up the index and unstage this path without changing worktree files");
            }
        } else {
            let diagnostics = result["data"]["diagnostics"]
                .as_array()
                .expect("status diagnostics");
            assert!(
                diagnostics.iter().any(|entry| entry
                    .as_str()
                    .is_some_and(|text| text.contains(TRACKED)
                        && text.contains("staged")
                        && text.contains("sd doctor"))),
                "status must explain the staged full-file edit: {result}"
            );
            assert!(
                diagnostics.iter().any(|entry| entry
                    .as_str()
                    .is_some_and(|text| text.contains("real-edit.txt")
                        && text.contains("staged-and-worktree"))),
                "status must expose the distinct index-only snapshot: {result}"
            );
        }
    }
    assert_eq!(
        fs::read(&index_path).expect("read preserved index"),
        index_before
    );
    assert_eq!(head(&fixture.main), head_before);
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("read full edit"),
        b"{\"staged\":true}\n"
    );
    assert_eq!(
        fs::read(fixture.main.join("real-edit.txt")).expect("read unstaged content"),
        b"original\n"
    );
}

#[test]
fn staged_index_diagnostics_report_deletion_typechange_and_conflicts() {
    for state in ["staged-delete", "staged-typechange", "conflicted"] {
        let fixture = DoctorRepo::new();
        let repository = Repository::open(&fixture.main).expect("open staged state fixture");
        let mut index = repository.index().expect("read staged state index");
        match state {
            "staged-delete" => {
                index
                    .remove_path(Path::new(TRACKED))
                    .expect("stage deletion");
                fs::remove_file(fixture.main.join(TRACKED)).expect("remove deleted worktree path");
            }
            "staged-typechange" => {
                let mut entry = index
                    .get_path(Path::new(TRACKED), 0)
                    .expect("read regular entry");
                entry.mode = 0o120000;
                entry.id = repository.blob(b"real-edit.txt").expect("write link blob");
                index
                    .add(&entry)
                    .expect("stage symlink mode without changing worktree file");
            }
            "conflicted" => {
                let mut entry = index
                    .get_path(Path::new(TRACKED), 0)
                    .expect("read conflict base");
                index
                    .remove_path(Path::new(TRACKED))
                    .expect("remove resolved entry");
                for stage in 1..=3 {
                    entry.flags = (entry.flags & !0x3000) | (stage << 12);
                    index.add(&entry).expect("write conflict stage");
                }
            }
            _ => unreachable!("fixture state is selected above"),
        }
        index.write().expect("persist staged state");
        let index_path = repository.path().join("index");
        let before = fs::read(&index_path).expect("save staged state index");
        let before_head = head(&fixture.main);
        {
            let result = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
            let record = result["data"]
                .as_array()
                .expect("doctor records")
                .iter()
                .find(|record| {
                    record["name"] == "git-index-staged"
                        && record["path"] == json!(fixture.main.join(TRACKED))
                })
                .expect("doctor must identify special index state");
            assert_eq!(record["issueKind"], state);
            assert_eq!(record["ok"], false);
            assert_eq!(fs::read(&index_path).expect("read retained index"), before);
            assert_eq!(head(&fixture.main), before_head);
        }
        let status = require_ok(fixture.run_sd(&fixture.main, &["status"]));
        assert!(
            status["data"]["diagnostics"]
                .as_array()
                .expect("status diagnostics")
                .iter()
                .any(|entry| entry
                    .as_str()
                    .is_some_and(|text| text.contains(TRACKED) && text.contains(state))),
            "status must identify {state}: {status}"
        );
        let worktree_before = fs::read(fixture.main.join(TRACKED)).ok();
        let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
        let record = fixed["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .find(|record| {
                record["name"] == "git-index-staged"
                    && record["path"] == json!(fixture.main.join(TRACKED))
            })
            .expect("special state repair");
        assert_eq!(record["fixStatus"], "unstaged");
        assert_eq!(record["issueKind"], state);
        assert_eq!(
            fs::read(record["backupPath"].as_str().expect("backup path")).expect("index backup"),
            before
        );
        let repaired = Repository::open(&fixture.main).expect("repaired special state");
        assert_eq!(
            repaired
                .index()
                .expect("index")
                .write_tree()
                .expect("index tree"),
            repaired
                .head()
                .expect("HEAD")
                .peel_to_tree()
                .expect("HEAD tree")
                .id()
        );
        assert_eq!(fs::read(fixture.main.join(TRACKED)).ok(), worktree_before);
        assert_eq!(head(&fixture.main), before_head);
    }
}

#[test]
fn doctor_fix_reattaches_default_head_without_changing_local_work() {
    let fixture = DoctorRepo::new();
    require_ok(fixture.run_sd(&fixture.main, &["stream"]));
    fixture.adopt(&fixture.main);
    let repository = Repository::open(&fixture.main).expect("open default repository");
    let before_head = head(&fixture.main);
    repository
        .set_head_detached(before_head)
        .expect("reproduce detached default HEAD");
    fs::write(fixture.main.join("real-edit.txt"), "staged\n").expect("write staged change");
    let mut index = repository.index().expect("open staged index");
    index
        .add_path(Path::new("real-edit.txt"))
        .expect("stage local change");
    index.write().expect("persist staged change");
    let head_blob = repository
        .head()
        .expect("HEAD")
        .peel_to_tree()
        .expect("HEAD tree")
        .get_path(Path::new("real-edit.txt"))
        .expect("HEAD entry")
        .id();
    fs::write(fixture.main.join("real-edit.txt"), "local work\n").expect("write unstaged change");
    fs::write(fixture.main.join("untracked.txt"), "untracked work\n")
        .expect("write untracked file");
    let diagnosis = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        diagnosis["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["issueKind"] == "detached-head" && record["action"] == "run `sd doctor fix`"
            }),
        "doctor must detect the detached default branch: {diagnosis}"
    );

    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let repaired = envelope(&output);
    assert_eq!(
        output.status.code(),
        Some(0),
        "staging and detached HEAD are repaired"
    );
    assert!(
        repaired["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .any(|record| record["name"] == "git-index-staged"
                && record["issueKind"] == "staged-and-worktree"
                && record["ok"] == true
                && record["fixStatus"] == "unstaged"),
        "doctor must report the unstaged snapshot: {repaired}"
    );

    assert!(
        repaired["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .any(|record| {
                record["recordType"] == "fix"
                    && record["issueKind"] == "detached-head"
                    && record["ok"] == true
            }),
        "doctor must report the attachment repair: {repaired}"
    );
    assert_eq!(
        repository
            .head()
            .expect("repaired HEAD")
            .name()
            .expect("HEAD name"),
        "refs/heads/main"
    );
    assert_eq!(head(&fixture.main), before_head);
    assert_eq!(
        fs::read_to_string(fixture.main.join("real-edit.txt")).expect("local work"),
        "local work\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.main.join("untracked.txt")).expect("untracked work"),
        "untracked work\n"
    );
    assert_eq!(
        Repository::open(&fixture.main)
            .expect("reopen repaired index")
            .index()
            .expect("repaired index")
            .get_path(Path::new("real-edit.txt"), 0)
            .expect("restored HEAD entry")
            .id,
        head_blob
    );
}

#[test]
fn doctor_accepts_a_healthy_detached_named_stream() {
    let fixture = DoctorRepo::new();
    require_ok(fixture.run_sd(&fixture.main, &["stream", "create", "feature"]));
    fixture.adopt(&fixture.main);

    require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));

    let repository = Repository::open(&fixture.main).expect("open named stream");
    assert!(repository.head_detached().expect("named stream attachment"));
    let status = require_ok(fixture.run_sd(&fixture.main, &["status"]));
    assert_eq!(status["data"]["summary"]["stream"], "feature");
}

#[test]
fn doctor_fix_preserves_detached_commits_when_the_default_branch_tip_differs() {
    let fixture = DoctorRepo::new();
    require_ok(fixture.run_sd(&fixture.main, &["stream"]));
    fixture.adopt(&fixture.main);
    let repository = Repository::open(&fixture.main).expect("open default repository");
    let branch_tip = head(&fixture.main);
    let parent = repository.find_commit(branch_tip).expect("branch commit");
    let tree = parent.tree().expect("branch tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
    let detached_tip = repository
        .commit(
            None,
            &signature,
            &signature,
            "detached work",
            &tree,
            &[&parent],
        )
        .expect("create detached commit");
    repository
        .set_head_detached(detached_tip)
        .expect("detach at different commit");

    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let result = envelope(&output);

    assert_eq!(
        output.status.code(),
        Some(1),
        "unsafe repair must refuse: {result}"
    );
    assert!(
        result["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["issueKind"] == "detached-head"
                    && record["detail"]
                        .as_str()
                        .expect("repair detail")
                        .contains("does not point to")
            }),
        "doctor must explain the branch-tip mismatch: {result}"
    );
    assert_eq!(head(&fixture.main), detached_tip);
    assert!(repository.head_detached().expect("preserved detached HEAD"));
    assert_eq!(
        repository
            .find_reference("refs/heads/main")
            .expect("main")
            .target(),
        Some(branch_tip)
    );
}

#[test]
fn doctor_fix_preserves_head_when_the_recorded_default_branch_is_missing() {
    let fixture = DoctorRepo::new();
    require_ok(fixture.run_sd(&fixture.main, &["stream"]));
    fixture.adopt(&fixture.main);
    let repository = Repository::open(&fixture.main).expect("open default repository");
    let before_head = head(&fixture.main);
    repository
        .set_head_detached(before_head)
        .expect("detach HEAD");
    repository
        .find_reference("refs/heads/main")
        .expect("recorded branch")
        .delete()
        .expect("remove recorded branch");

    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let result = envelope(&output);

    assert_eq!(
        output.status.code(),
        Some(1),
        "missing branch must refuse: {result}"
    );
    assert!(
        result["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["issueKind"] == "detached-head"
                    && record["detail"]
                        .as_str()
                        .expect("repair detail")
                        .contains("cannot repair detached default HEAD")
            }),
        "doctor must report failed safe repair: {result}"
    );
    assert_eq!(head(&fixture.main), before_head);
    assert!(repository.head_detached().expect("preserved detached HEAD"));
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("local bytes"),
        CONTENT
    );
}

#[test]
fn doctor_fix_preserves_healthy_shared_excludes_in_linked_worktrees() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    let repository = Repository::open(&linked).expect("open linked repository");
    let exclude = repository.commondir().join("info").join("exclude");
    let contents = "# retained shared exclude\n/.sd/\n";
    fs::write(&exclude, contents).expect("seed healthy shared exclude");
    let before_head = head(&linked);

    require_ok(fixture.run_sd(&linked, &["doctor", "fix"]));

    assert_eq!(
        fs::read_to_string(exclude).expect("shared exclude"),
        contents
    );
    assert_eq!(
        head(&linked),
        before_head,
        "doctor must preserve linked HEAD"
    );
    assert_eq!(
        fs::read(linked.join(TRACKED)).expect("tracked bytes"),
        CONTENT
    );
}

#[test]
fn doctor_fix_repairs_shared_excludes_in_linked_worktrees() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    let repository = Repository::open(&linked).expect("open linked repository");
    let exclude = repository.commondir().join("info").join("exclude");
    fs::write(&exclude, "# retained shared exclude\n").expect("damage shared workspace exclude");
    let diagnosis = envelope(&fixture.run_sd(&linked, &["doctor"]));
    assert!(
        diagnosis["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["issueKind"] == "workspace-exclude"
                    && record["action"] == "run `sd doctor fix`"
            }),
        "fixture must reproduce the recommended repair: {diagnosis}"
    );
    let before_head = head(&linked);

    let repaired = require_ok(fixture.run_sd(&linked, &["doctor", "fix"]));

    assert!(
        repaired["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .any(|record| {
                record["recordType"] == "fix"
                    && record["issueKind"] == "workspace-exclude"
                    && record["path"] == json!(exclude)
                    && record["ok"] == true
            }),
        "repair must name the shared exclude: {repaired}"
    );
    assert_eq!(
        fs::read_to_string(exclude).expect("repaired shared exclude"),
        "# retained shared exclude\n/.sd/\n"
    );
    assert_eq!(
        head(&linked),
        before_head,
        "doctor must preserve linked HEAD"
    );
    assert_eq!(
        fs::read(linked.join(TRACKED)).expect("tracked bytes"),
        CONTENT
    );
}

#[test]
fn doctor_fix_clears_phantom_status_and_preserves_real_edits() {
    let fixture = DoctorRepo::new();
    fixture.seed_phantom();
    fs::write(fixture.main.join("real-edit.txt"), "keep this edit\n").expect("seed real edit");
    let repository = Repository::open(&fixture.main).expect("open phantom repository");
    let before_head = head(&fixture.main);
    let before_index = repository
        .index()
        .expect("read index")
        .iter()
        .map(|entry| (entry.path, entry.id, entry.mode))
        .collect::<Vec<_>>();
    let diagnosis = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        diagnosis["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["issueKind"] == "phantom-dirty"
                    && record["path"]
                        .as_str()
                        .is_some_and(|path| path.ends_with(TRACKED))
            }),
        "fixture must reproduce the recorded phantom diagnosis: {diagnosis}"
    );

    let repaired = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        repaired["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .any(|record| {
                record["recordType"] == "fix"
                    && record["issueKind"] == "phantom-dirty"
                    && record["ok"] == true
            }),
        "doctor must report the recommended repair: {repaired}"
    );
    let repository =
        Repository::open(&fixture.main).expect("reopen repository after the repair process");
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("tracked bytes"),
        CONTENT
    );
    assert_eq!(
        fs::read_to_string(fixture.main.join("real-edit.txt")).expect("real edit"),
        "keep this edit\n"
    );
    assert_eq!(
        repository
            .status_file(Path::new("real-edit.txt"))
            .expect("real edit status"),
        Status::WT_MODIFIED
    );
    assert_eq!(
        head(&fixture.main),
        before_head,
        "doctor must preserve HEAD"
    );
    assert_eq!(
        Repository::open(&fixture.main)
            .expect("reopen repaired repository")
            .index()
            .expect("read repaired index")
            .iter()
            .map(|entry| (entry.path, entry.id, entry.mode))
            .collect::<Vec<_>>(),
        before_index,
        "repair must preserve every staged blob and mode"
    );
    let cached_size = repository
        .index()
        .expect("read repaired stat cache")
        .get_path(Path::new(TRACKED), 0)
        .expect("read repaired tracked entry")
        .file_size;
    assert_eq!(
        repository
            .status_file(Path::new(TRACKED))
            .expect("read persisted repaired phantom status"),
        Status::CURRENT,
        "a reported phantom repair must leave the tracked path clean; cached index size={cached_size}, actual size={}: {repaired}",
        CONTENT.len()
    );
}
