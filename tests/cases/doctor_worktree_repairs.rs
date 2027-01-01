use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature, Status};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::fs::{self, FileTimes, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, SystemTime};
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
        let mut config = repository
            .config()
            .expect("open doctor Git config")
            .open_level(git2::ConfigLevel::Local)
            .expect("open doctor local Git config");
        config
            .set_str("user.name", "Soda Test")
            .expect("set fixture user.name");
        config
            .set_str("user.email", "soda-test@example.invalid")
            .expect("set fixture user.email");
        config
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
        crate::support::native_cli::run_in_process_output(cwd, &self.home, args)
    }

    fn adopt(&self, cwd: &Path) {
        require_ok(self.run_sd(cwd, &["init"]));
        // Keep metadata spelling consistent so unrelated repair cannot consume the exclude finding.
        let meta_path = self.main.join(".sd").join("meta.json");
        let mut meta: Value =
            serde_json::from_slice(&fs::read(&meta_path).expect("read fixture metadata"))
                .expect("parse fixture metadata");
        meta["repoPath"] = json!(self.main);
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

#[test]
fn doctor_reports_and_releases_stale_chunks_to_default() {
    let fixture = DoctorRepo::new();
    let cwd = &fixture.main;
    let path = cwd.join(TRACKED);
    fs::write(&path, b"{ \n  \"setting\": true\n} \n").expect("write two separate edits");
    require_ok(fixture.run_sd(cwd, &["assign", "-c", "keeper", TRACKED]));
    require_ok(fixture.run_sd(cwd, &["chunk", "-c", "stale-owner", "tracked.json:1-1"]));
    let edited = b"{  \n  \"setting\": true\n} \n";
    fs::write(&path, edited).expect("edit the first chunk after assignment");

    let repository = Repository::open(cwd).expect("open fixture repository");
    let mut index = repository.index().expect("read fixture index");
    let mut entry = index
        .get_path(Path::new("real-edit.txt"), 0)
        .expect("read unrelated clean index entry");
    entry.ctime = git2::IndexTime::new(0, 0);
    entry.mtime = git2::IndexTime::new(0, 0);
    entry.file_size = 0;
    index.add(&entry).expect("erase unrelated stat cache");
    index.write().expect("persist erased cache");

    let submit = envelope(&fixture.run_sd(cwd, &["submit", "-c", "stale-owner", "-d", "stale"]));
    assert!(
        submit["error"].as_str().is_some_and(
            |error| error.contains("edited after they were assigned: 1-1 (stale-owner)")
        ),
        "fixture must reproduce the stale ownership refusal: {submit}"
    );
    let original_head = head(cwd);
    let pending_path = cwd
        .join(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    let pending_before_scan = fs::read(&pending_path).expect("read pending state before doctor");
    let scan_output = fixture.run_sd(cwd, &["doctor"]);
    let scan = envelope(&scan_output);
    assert!(
        scan["data"]
            .as_array()
            .is_some_and(|records| records.iter().any(|record| {
                record["recordType"] == "issue" && record["name"] == "index-stat-cache"
            })),
        "fixture must reproduce an unrelated stat cache issue: {scan}"
    );
    assert!(
        scan_output.status.code() == Some(1)
            && scan["data"]
                .as_array()
                .is_some_and(|records| records.iter().any(|record| {
                    record["recordType"] == "issue"
                        && record["issueKind"] == "stale-chunk-assignment"
                        && record["path"] == TRACKED
                        && record["action"] == "run `sd doctor fix`"
                        && record["detail"]
                            .as_str()
                            .is_some_and(|detail| detail.contains("1-1 (stale-owner)"))
                })),
        "doctor must identify the stale range and its former owner: {scan}"
    );
    assert_eq!(
        fs::read(&pending_path).expect("read pending state after doctor"),
        pending_before_scan,
        "doctor without fix must not change pending state"
    );

    let repair = require_ok(fixture.run_sd(cwd, &["doctor", "fix"]));
    assert!(
        repair["data"]
            .as_array()
            .is_some_and(|records| records.iter().any(|record| {
                record["recordType"] == "fix"
                    && record["issueKind"] == "stale-chunk-assignment"
                    && record["action"] == "released to default"
            })),
        "doctor fix must report moving the stale range to default: {repair}"
    );
    assert_eq!(head(cwd), original_head, "repair must not commit");
    assert_eq!(fs::read(&path).expect("read repaired worktree"), edited);
    require_ok(fixture.run_sd(cwd, &["doctor"]));
    let second_fix = require_ok(fixture.run_sd(cwd, &["doctor", "fix"]));
    assert_eq!(second_fix["data"], json!([]), "repair must be idempotent");

    require_ok(fixture.run_sd(cwd, &["submit", "-d", "recovered default"]));
    let repository = GitRepository::discover(cwd).expect("open repaired repository");
    let committed = repository
        .read_head_worktree_form(Path::new(TRACKED))
        .expect("read default commit")
        .expect("default commit contains tracked file");
    assert_eq!(
        committed, b"{  \n  \"setting\": true\n}\n",
        "default must receive the stale edit but not the valid named edit"
    );
    assert_eq!(fs::read(&path).expect("read remaining worktree"), edited);
    require_ok(fixture.run_sd(cwd, &["submit", "-c", "keeper", "-d", "valid named edit"]));
}

#[test]
fn doctor_repairs_stale_chunk_assignments_on_binary_files() {
    let fixture = DoctorRepo::new();
    let cwd = &fixture.main;
    let path = cwd.join("payload.bin");
    fs::write(&path, b"header\0\nbase\n").expect("write binary file");
    require_ok(fixture.run_sd(cwd, &["submit", "-d", "track binary file"]));
    fs::write(&path, b"header\0\nassigned\n").expect("edit binary file");
    require_ok(fixture.run_sd(cwd, &["chunk", "-c", "binary-owner", "payload.bin:2-2"]));
    let opened = require_ok(fixture.run_sd(cwd, &["opened", "-c", "binary-owner"]));
    assert_eq!(
        opened["data"]["changelists"][0]["files"][0]["type"], "binary",
        "fixture must exercise a binary-classified file: {opened}"
    );
    let edited = b"header\0\nedited again\n";
    fs::write(&path, edited).expect("edit binary chunk after assignment");

    let submit = envelope(&fixture.run_sd(cwd, &["submit", "-c", "binary-owner", "-d", "stale"]));
    assert!(
        submit["error"].as_str().is_some_and(
            |error| error.contains("edited after they were assigned: 2-2 (binary-owner)")
        ),
        "fixture must reproduce the stale ownership refusal: {submit}"
    );
    let scan = envelope(&fixture.run_sd(cwd, &["doctor"]));
    assert!(
        scan["data"]
            .as_array()
            .is_some_and(|records| records.iter().any(|record| {
                record["issueKind"] == "stale-chunk-assignment" && record["path"] == "payload.bin"
            })),
        "doctor must report the same stale binary assignment as submit: {scan}"
    );
    require_ok(fixture.run_sd(cwd, &["doctor", "fix"]));
    require_ok(fixture.run_sd(cwd, &["submit", "-d", "recovered binary edit"]));
    let repository = GitRepository::discover(cwd).expect("open repaired binary repository");
    assert_eq!(
        repository
            .read_head_worktree_form("payload.bin")
            .expect("read binary commit")
            .expect("default commit contains binary file"),
        edited
    );
}

#[test]
fn doctor_fix_repairs_retired_unsubmit_guard_layout() {
    let fixture = DoctorRepo::new();
    let guard = fixture.main.join(".sd").join("unsubmit-guard");
    let reader = guard
        .join("readers")
        .join("6a4c42b9-28e6-41ce-8ac0-3d945b500544");
    fs::create_dir_all(reader.join(".lock.lock")).expect("seed abandoned reader lease");
    for directory in [
        guard.clone(),
        guard.join("admission"),
        reader,
        guard.join("worktrees").join("main"),
    ] {
        fs::create_dir_all(&directory).expect("seed retired guard directory");
        fs::write(directory.join(".lock"), []).expect("seed retired guard sentinel");
    }

    let repair = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let records = repair["data"]
        .as_array()
        .expect("doctor repair records must be an array");
    assert!(
        records.iter().any(|record| {
            record["recordType"] == "fix" && record["ok"] == true && record["path"] == json!(guard)
        }),
        "doctor fix must report successful repair of the retired guard layout: {repair}"
    );
}

#[test]
fn doctor_reports_reference_lock_that_blocks_submit() {
    let fixture = DoctorRepo::new();
    fs::write(fixture.main.join(TRACKED), b"{\"setting\": false}\n")
        .expect("write pending submit content");
    let lock_path = fixture.main.join(".git").join("refs/heads/main.lock");
    fs::write(&lock_path, []).expect("seed captured zero-byte reference lock");
    OpenOptions::new()
        .write(true)
        .open(&lock_path)
        .expect("open captured reference lock")
        .set_times(
            FileTimes::new()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(1_796_063_677_035)),
        )
        .expect("restore captured reference lock modification time");

    let submit_output = fixture.run_sd(&fixture.main, &["submit", "-d", "por"]);
    let submit = envelope(&submit_output);
    let error = submit["error"].as_str().expect("submit error message");
    if submit_output.status.code() != Some(1)
        || !error.contains("reference-transaction CAS update failed")
        || !error.contains("main.lock")
        || !error.contains("Locked")
    {
        panic!("fixture did not reproduce the captured submit failure: {submit}");
    }
    eprintln!("captured submit failure reproduced: {submit}");

    let diagnosis = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    let records = diagnosis["data"]
        .as_array()
        .expect("doctor records must be an array");
    assert!(
        records.iter().any(|record| {
            record["ok"] == false
                && record["path"]
                    .as_str()
                    .is_some_and(|path| Path::new(path) == lock_path)
                && record["action"]
                    .as_str()
                    .is_some_and(|action| !action.trim().is_empty())
        }),
        "doctor must report the reference lock that blocks submit, with its path and an inspection action: {diagnosis}"
    );
}

#[test]
fn doctor_preserves_live_reference_locks_in_both_modes() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open locked repository");
    let lock_path = repository.path().join("refs/heads/main.lock");
    let mut transaction = repository
        .transaction()
        .expect("start reference transaction");
    transaction
        .lock_ref("refs/heads/main")
        .expect("hold main lock");

    for args in [vec!["doctor"], vec!["doctor", "fix"]] {
        let output = fixture.run_sd(&fixture.main, &args);
        let result = envelope(&output);
        assert!(
            result["data"]
                .as_array()
                .expect("doctor records")
                .iter()
                .any(|record| {
                    record["ok"] == false
                        && record["path"]
                            .as_str()
                            .is_some_and(|path| Path::new(path) == lock_path)
                }),
            "doctor must report a reference lock held by a live writer: {result}"
        );
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(fs::read(&lock_path).expect("live lock remains"), b"");
        let mut competing = repository
            .transaction()
            .expect("start competing transaction");
        let error = competing
            .lock_ref("refs/heads/main")
            .expect_err("doctor must preserve the live writer's lock");
        assert_eq!(error.code(), git2::ErrorCode::Locked);
    }

    drop(transaction);
    let healthy = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    assert_eq!(healthy["data"], json!([]));
}

#[test]
fn doctor_reports_shared_reference_lock_in_linked_worktree() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    let repository = Repository::open(&linked).expect("open linked repository");
    let commit = repository
        .find_commit(head(&linked))
        .expect("linked HEAD commit");
    repository
        .branch("linked", &commit, false)
        .expect("create linked branch");
    repository
        .set_head("refs/heads/linked")
        .expect("attach linked HEAD");
    let lock_path = fixture.main.join(".git").join("refs/heads/linked.lock");
    let mut transaction = repository.transaction().expect("start linked transaction");
    transaction
        .lock_ref("refs/heads/linked")
        .expect("hold shared branch lock");

    let result = envelope(&fixture.run_sd(&linked, &["doctor"]));
    assert!(
        result["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["ok"] == false
                    && record["path"]
                        .as_str()
                        .is_some_and(|path| Path::new(path) == lock_path)
            }),
        "doctor must locate a linked worktree's branch lock in the common Git directory: {result}"
    );
}

#[test]
fn doctor_reports_named_reference_locks_and_private_head_locks() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    require_ok(fixture.run_sd(&linked, &["stream", "create", "diagnostic"]));
    let repository = Repository::open(&linked).expect("open named stream repository");
    let named_ref = "refs/sd/streams/diagnostic";
    let shared_lock = fixture.main.join(".git").join(format!("{named_ref}.lock"));
    let private_lock = repository.path().join("HEAD.lock");
    let mut transaction = repository.transaction().expect("start named transaction");
    transaction
        .lock_ref(named_ref)
        .expect("hold named stream lock");
    transaction
        .lock_ref("HEAD")
        .expect("hold private HEAD lock");

    for args in [vec!["doctor"], vec!["doctor", "fix"]] {
        let result = envelope(&fixture.run_sd(&linked, &args));
        let paths = result["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .filter(|record| record["ok"] == false)
            .filter_map(|record| record["path"].as_str().map(PathBuf::from))
            .collect::<Vec<_>>();
        assert!(
            paths.contains(&shared_lock) && paths.contains(&private_lock),
            "doctor must report both shared named-stream and worktree-private HEAD locks: {result}"
        );
        assert_eq!(fs::read(&shared_lock).expect("shared lock remains"), b"");
        assert_eq!(fs::read(&private_lock).expect("private lock remains"), b"");
    }

    let other_worktree = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        other_worktree["data"]
            .as_array()
            .expect("other worktree records")
            .iter()
            .all(|record| record["name"] != "git-reference-lock"),
        "another worktree must not inherit unrelated reference locks: {other_worktree}"
    );
}

#[test]
fn doctor_reports_private_head_reference_lock_with_malformed_stream_state() {
    let fixture = DoctorRepo::new();
    let linked = fixture.linked_worktree();
    let repository = Repository::open(&linked).expect("open detached repository");
    let lock_path = repository.path().join("HEAD.lock");
    fs::write(&lock_path, []).expect("seed private HEAD lock");
    fs::write(fixture.main.join(".sd").join("streams.json"), b"{")
        .expect("seed malformed shared stream metadata");

    for args in [vec!["doctor"], vec!["doctor", "fix"]] {
        let result = envelope(&fixture.run_sd(&linked, &args));
        assert!(
            result["data"]
                .as_array()
                .expect("doctor records")
                .iter()
                .any(|record| {
                    record["ok"] == false
                        && record["path"].as_str().is_some_and(|path| Path::new(path) == lock_path)
                        && record["action"].as_str().is_some_and(|action| action.contains("sd journal"))
                }),
            "malformed stream metadata must not hide the private HEAD lock or its inspection action: {result}"
        );
        assert_eq!(
            fs::read(&lock_path).expect("private HEAD lock remains"),
            b""
        );
    }
}

#[test]
fn doctor_fix_recovers_stale_reference_locks_without_live_handles() {
    let fixture = DoctorRepo::new();
    let locks = [
        fixture.main.join(".git").join("HEAD.lock"),
        fixture.main.join(".git").join("refs/heads/main.lock"),
    ];
    for path in &locks {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .expect("seed captured empty reference lock");
        file.set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(48 * 60 * 60)),
        )
        .expect("reproduce the two-day-old captured reference locks");
    }
    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let result = envelope(&output);
    let records = result["data"].as_array().expect("doctor repair records");
    assert!(
        locks.iter().all(|path| records.iter().any(|record| {
            record["recordType"] == "fix"
                && record["path"]
                    .as_str()
                    .is_some_and(|value| Path::new(value) == path)
                && record["ok"] == true
                && record["fixStatus"] == "removed"
        })),
        "doctor fix must recover the stale locks: {result}"
    );
    {
        require_ok(output);
        let healthy = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
        assert_eq!(healthy["data"], json!([]));
        fs::write(fixture.main.join(TRACKED), b"{\"setting\": false}\n")
            .expect("write content after recovery");
        require_ok(fixture.run_sd(
            &fixture.main,
            &["submit", "-d", "Submit after lock recovery"],
        ));
    }
}

/// One method covers every lock file of Git. A crashed Git leaves content in most of them, and a
/// config that cannot be read must not stop the repair.
#[test]
fn doctor_fix_reclaims_every_unowned_git_lock_past_the_default_age() {
    // Only Windows can prove that no process has the file open, so other platforms wait longer.
    let default_age = Duration::from_secs(if cfg!(windows) { 5 * 60 } else { 24 * 60 * 60 });
    let age = |path: &Path, age: Duration| {
        OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open lock")
            .set_times(FileTimes::new().set_modified(SystemTime::now() - age))
            .expect("age lock");
    };
    let mentions = |result: &Value, kind: &str, path: &Path| {
        result["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["recordType"] == kind
                    && record["ok"] == (kind == "fix")
                    && record["path"]
                        .as_str()
                        .is_some_and(|value| Path::new(value) == path)
            })
    };
    let fixture = DoctorRepo::new();
    require_ok(fixture.run_sd(&fixture.main, &["stream", "create", "other"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "switch", "default"]));
    let git_dir = fixture.main.join(".git");
    let names = [
        "HEAD.lock",
        "refs/heads/main.lock",
        "refs/sd/streams/other.lock",
        "index.lock",
        "config.lock",
        "packed-refs.lock",
    ];
    let locks = names.map(|name| git_dir.join(name));
    for path in &locks {
        fs::create_dir_all(path.parent().expect("lock directory")).expect("lock directory");
        fs::write(path, b"unfinished write\n").expect("seed lock");
        age(path, default_age + Duration::from_secs(60));
    }

    let check = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    for path in &locks {
        assert!(mentions(&check, "issue", path), "{path:?}: {check}");
    }
    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let result = envelope(&output);
    for path in &locks {
        assert!(mentions(&result, "fix", path), "{path:?}: {result}");
        assert!(!path.exists(), "{path:?}");
    }
    require_ok(output);
    let healthy = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    assert_eq!(healthy["data"], json!([]));
    fs::write(fixture.main.join(TRACKED), b"{\"setting\": false}\n").expect("edit");
    require_ok(fixture.run_sd(&fixture.main, &["submit", "-d", "After lock recovery"]));

    for path in &locks {
        fs::write(path, []).expect("seed recent lock");
        age(path, default_age - Duration::from_secs(60));
    }
    let recent = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    for path in &locks {
        // A recent lock on a stream that this worktree does not use is normal.
        let reported = !path.ends_with("other.lock");
        assert_eq!(
            mentions(&recent, "issue", path),
            reported,
            "{path:?}: {recent}"
        );
        assert!(path.exists(), "{path:?}");
        fs::remove_file(path).expect("release lock");
    }

    fs::write(fixture.main.join(".sd").join("config.json"), b"{").expect("damage config");
    fs::write(&locks[3], b"unfinished write\n").expect("seed index lock");
    age(&locks[3], default_age + Duration::from_secs(60));
    let result = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(mentions(&result, "fix", &locks[3]), "{result}");
}

#[test]
fn doctor_fix_reclaims_recent_dead_soda_reference_locks() {
    let fixture = DoctorRepo::new();
    let git_dir = fixture.main.join(".git");
    let locks = [
        ("HEAD.lock", git_dir.join("HEAD.lock")),
        ("refs/heads/main.lock", git_dir.join("refs/heads/main.lock")),
    ];
    for (relative, path) in &locks {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .expect("seed recent empty reference lock");
        let mut owner =
            soda_rs::locks::write_git_lock_owner(path).expect("write reference lock owner sidecar");
        owner.pid = 0;
        fs::write(
            soda_rs::locks::git_lock_owner_path(path),
            serde_json::to_vec(&owner).expect("serialize dead Soda owner"),
        )
        .expect("persist dead Soda owner sidecar");
        let snapshot = soda_rs::doctor::reference_lock_snapshot(&git_dir, Path::new(relative))
            .expect("snapshot dead Soda reference lock");
        assert!(
            matches!(
                snapshot.ownership,
                soda_rs::locks::GitLockOwnership::SodaDead(_)
            ),
            "precondition: fixture lock {relative} must classify as SodaDead"
        );
    }

    let diagnosis_output = fixture.run_sd(&fixture.main, &["doctor"]);
    assert_eq!(diagnosis_output.status.code(), Some(1));
    let diagnosis = envelope(&diagnosis_output);
    let diagnosis_records = diagnosis["data"]
        .as_array()
        .expect("doctor diagnosis records");
    for (_, path) in &locks {
        assert!(
            diagnosis_records.iter().any(|record| {
                record["recordType"] == "issue"
                    && record["name"] == "git-reference-lock"
                    && record["ok"] == false
                    && record["path"]
                        .as_str()
                        .is_some_and(|value| Path::new(value) == path)
                    && record["detail"]
                        .as_str()
                        .is_some_and(|detail| detail.contains("dead Soda"))
                    && record["action"]
                        .as_str()
                        .is_some_and(|action| action.contains("sd doctor fix"))
            }),
            "doctor must identify dead Soda reference lock {} and direct to sd doctor fix: {diagnosis}",
            path.display()
        );
    }

    let repair_output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let repaired = envelope(&repair_output);
    let repair_records = repaired["data"].as_array().expect("doctor fix records");
    for (_, path) in &locks {
        assert!(
            repair_records.iter().any(|record| {
                record["recordType"] == "fix"
                    && record["name"] == "git-reference-lock"
                    && record["ok"] == true
                    && record["fixStatus"] == "removed"
                    && record["path"]
                        .as_str()
                        .is_some_and(|value| Path::new(value) == path)
            }),
            "doctor fix must reclaim recent dead Soda reference lock {}: {repaired}",
            path.display()
        );
        assert!(
            !path.exists(),
            "dead Soda reference lock must be removed: {}",
            path.display()
        );
        assert!(
            !soda_rs::locks::git_lock_owner_path(path).exists(),
            "dead Soda reference lock owner sidecar must be removed: {}",
            path.display()
        );
    }
    require_ok(repair_output);

    let healthy = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    assert_eq!(healthy["data"], json!([]));
    fs::write(fixture.main.join(TRACKED), b"{\"setting\": false}\n")
        .expect("write content after dead Soda reference lock recovery");
    require_ok(fixture.run_sd(
        &fixture.main,
        &[
            "submit",
            "-d",
            "Submit after dead Soda reference lock recovery",
        ],
    ));
}

#[test]
fn doctor_fix_preserves_reference_locks_without_safe_recovery_proof() {
    for case in ["recent", "held", "configured"] {
        let fixture = DoctorRepo::new();
        let lock_path = fixture.main.join(".git").join("refs/heads/main.lock");
        let contents: &[u8] = b"";
        let held = {
            fs::write(&lock_path, contents).expect("seed reference lock");
            let file = OpenOptions::new()
                .write(true)
                .open(&lock_path)
                .expect("open lock");
            if case != "recent" {
                file.set_times(
                    FileTimes::new()
                        .set_modified(SystemTime::now() - Duration::from_secs(48 * 60 * 60)),
                )
                .expect("age reference lock");
            }
            if case == "held" {
                Some(file)
            } else {
                None
            }
        };
        let args = if case == "configured" {
            vec!["-g", "doctor.indexLockStaleHours=72", "doctor", "fix"]
        } else {
            vec!["doctor", "fix"]
        };
        let result = envelope(&fixture.run_sd(&fixture.main, &args));
        // Only Windows can prove that a process has the file open. Elsewhere the age of 24 hours decides.
        if case == "held" && !cfg!(windows) {
            let records = result["data"].as_array().expect("doctor records");
            assert!(
                records.iter().any(|record| {
                    record["recordType"] == "fix"
                        && record["ok"] == true
                        && record["path"]
                            .as_str()
                            .is_some_and(|value| Path::new(value) == lock_path)
                }),
                "doctor must remove a lock that is older than 24 hours: {result}"
            );
            assert!(!lock_path.exists());
            continue;
        }
        assert!(
            result["data"]
                .as_array()
                .expect("doctor records")
                .iter()
                .any(|record| {
                    record["recordType"] == "issue"
                        && record["ok"] == false
                        && record["path"]
                            .as_str()
                            .is_some_and(|value| Path::new(value) == lock_path)
                }),
            "doctor must preserve and report the {case} reference lock: {result}"
        );
        assert_eq!(
            fs::read(&lock_path).expect("reference lock retained"),
            contents
        );
        drop(held);
    }
}

#[test]
#[cfg(windows)]
fn doctor_fix_preserves_reference_locks_below_redirected_directories() {
    let fixture = DoctorRepo::new();
    let heads = fixture.main.join(".git").join("refs").join("heads");
    let redirected = fixture.root.join("redirected-heads");
    fs::rename(&heads, &redirected).expect("move the reference directory");
    let status = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&heads)
        .arg(&redirected)
        .status()
        .expect("create a real Windows junction without symlink privileges");
    if !status.success() {
        panic!("could not create the junction fixture");
    }
    let lock_path = heads.join("main.lock");
    fs::write(&lock_path, []).expect("seed redirected reference lock");
    OpenOptions::new()
        .write(true)
        .open(&lock_path)
        .expect("open redirected lock")
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(48 * 60 * 60)),
        )
        .expect("age redirected lock");
    let result = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        result["data"]
            .as_array()
            .expect("doctor records")
            .iter()
            .any(|record| {
                record["recordType"] == "issue"
                    && record["path"]
                        .as_str()
                        .is_some_and(|value| Path::new(value) == lock_path)
            }),
        "doctor must preserve and report a reference lock below a redirected directory: {result}"
    );
    assert_eq!(
        fs::read(redirected.join("main.lock")).expect("redirected lock retained"),
        b""
    );
}

#[test]
#[cfg(windows)]
fn doctor_fix_recovers_stale_reference_locks_below_workspace_parent_junction() {
    struct JunctionGuard {
        junction: PathBuf,
        root: PathBuf,
    }

    impl Drop for JunctionGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.junction);
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    let fixture = DoctorRepo::new();
    let alias_root =
        std::env::temp_dir().join(format!("soda-doctor-junction-alias-{}", Uuid::new_v4()));
    fs::create_dir_all(&alias_root).expect("create junction parent container");
    let alias_repos = alias_root.join("repos");
    let _guard = JunctionGuard {
        junction: alias_repos.clone(),
        root: alias_root,
    };
    let status = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&alias_repos)
        .arg(&fixture.root)
        .status()
        .expect("create workspace-parent Windows junction");
    assert!(
        status.success(),
        "could not create workspace-parent junction"
    );

    let aliased_main = alias_repos.join("main");
    let meta_path = fixture.main.join(".sd").join("meta.json");
    let mut meta: Value =
        serde_json::from_slice(&fs::read(&meta_path).expect("read fixture metadata"))
            .expect("parse fixture metadata");
    meta["repoPath"] = json!(&aliased_main);
    fs::write(
        meta_path,
        serde_json::to_vec(&meta).expect("serialize aliased fixture metadata"),
    )
    .expect("write aliased fixture metadata");

    let physical_locks = [
        fixture.main.join(".git").join("HEAD.lock"),
        fixture.main.join(".git").join("refs/heads/main.lock"),
    ];
    let aliased_locks = [
        aliased_main.join(".git").join("HEAD.lock"),
        aliased_main.join(".git").join("refs/heads/main.lock"),
    ];
    for path in &physical_locks {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .expect("seed stale empty reference lock");
        file.set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(48 * 60 * 60)),
        )
        .expect("age stale reference lock");
    }

    fs::write(aliased_main.join(TRACKED), b"{\"setting\": false}\n")
        .expect("modify tracked file through workspace junction");
    let blocked_submit = fixture.run_sd(&aliased_main, &["submit", "-d", "por"]);
    assert!(
        !blocked_submit.status.success(),
        "stale main.lock must block submit before doctor fix"
    );
    let blocked_result = envelope(&blocked_submit);
    let submit_error = blocked_result["error"]
        .as_str()
        .expect("submit CAS error string");
    assert!(
        submit_error.contains("reference-transaction CAS update failed")
            && submit_error.contains("main.lock"),
        "submit must fail on main.lock CAS before recovery: {blocked_result}"
    );

    let output = fixture.run_sd(&aliased_main, &["doctor", "fix"]);
    let result = envelope(&output);
    let records = result["data"].as_array().expect("doctor repair records");
    assert!(
        aliased_locks.iter().all(|path| records.iter().any(|record| {
            record["recordType"] == "fix"
                && record["name"] == "git-reference-lock"
                && record["ok"] == true
                && record["fixStatus"] == "removed"
                && record["path"]
                    .as_str()
                    .is_some_and(|value| Path::new(value) == path)
        })),
        "doctor fix must recover stale reference locks reached through a workspace-parent junction: {result}"
    );
    require_ok(output);
    for path in &physical_locks {
        assert!(
            !path.exists(),
            "stale physical reference lock must be removed: {}",
            path.display()
        );
    }

    let healthy = require_ok(fixture.run_sd(&aliased_main, &["doctor"]));
    assert_eq!(healthy["data"], json!([]));
    require_ok(fixture.run_sd(
        &aliased_main,
        &["submit", "-d", "Submit after junction lock recovery"],
    ));
}

#[test]
fn doctor_fix_reclaims_safe_stale_lock_and_temp_residue() {
    let fixture = DoctorRepo::new();
    let git_dir = fixture.main.join(".git");
    let index_path = git_dir.join("index");
    let index_lock = git_dir.join("index.lock");
    fs::copy(&index_path, &index_lock).expect("seed stale Git index lock");
    OpenOptions::new()
        .write(true)
        .open(&index_lock)
        .expect("open stale Git index lock")
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )
        .expect("age stale Git index lock");

    let workspace = fixture.main.join(".sd");
    let sentinel = workspace.join(".lock");
    fs::write(&sentinel, []).expect("seed persistent workspace lock sentinel");
    let pending_temp = workspace
        .join("worktrees")
        .join("main")
        .join("pending.json.tmp.4294967295.1793388819515");
    fs::write(
        workspace
            .join("worktrees")
            .join("main")
            .join("pending.json"),
        br#"{"version":2,"changelists":{}}"#,
    )
    .expect("seed canonical pending state");
    fs::write(&pending_temp, b"{ \"version\": 2 }").expect("seed orphaned atomic temp");

    let diagnosis = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    let records = diagnosis["data"]
        .as_array()
        .expect("doctor records must be an array");
    for expected in ["git-index-lock", "registered-temp-residue"] {
        assert!(
            records
                .iter()
                .any(|record| { record["name"] == expected && record["ok"] == false }),
            "doctor must reproduce {expected}: {diagnosis}"
        );
    }
    assert!(
        !records
            .iter()
            .any(|record| record["name"] == "repo-sd-structure"),
        "persistent zero-byte lock sentinel must not be reported as residue: {diagnosis}"
    );

    require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(!index_lock.exists(), "stale Git index lock must be removed");
    assert!(
        sentinel.is_file(),
        "the persistent workspace lock sentinel must remain"
    );
    assert!(
        !pending_temp.exists(),
        "dead-writer atomic temp residue must be removed"
    );
}

#[test]
fn doctor_fix_reclaims_completed_ownership_transition_before_submit() {
    let fixture = DoctorRepo::new();
    fs::write(fixture.main.join(TRACKED), b"{\"setting\": false}\n")
        .expect("write post-transition work");
    let repository = Repository::open(&fixture.main).expect("open ownership repository");
    let head = repository
        .head()
        .expect("ownership fixture HEAD")
        .target()
        .expect("ownership fixture HEAD target")
        .to_string();
    let pending_path = fixture
        .main
        .join(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    fs::create_dir_all(pending_path.parent().expect("pending parent"))
        .expect("create pending directory");
    let pending = json!({
        "version": 3,
        "changelists": {
            "default": {
                "description": "<created by soda; use 'sd change' to add description>",
                "files": [{
                    "workspacePath": TRACKED,
                    "depotPath": "//depot/tracked.json",
                    "action": "edit",
                    "type": "text",
                    "haveRev": head,
                    "openedAt": "2026-11-22T00:00:00.000Z",
                    "auto": true
                }],
                "createdAt": "1970-01-01T00:00:00.000Z",
                "updatedAt": "2026-11-22T00:00:00.000Z"
            }
        },
        "transition": {
        "version": 1,
        "operationId": "completed-submit",
        "command": "submit",
        "args": ["-c", "default", "-d", "completed"],
        "sourcePending": "0".repeat(64),
        "stagedPending": "1".repeat(64),
        "head": {
            "sha": head,
            "ref": "refs/heads/main"
        },
        "refs": [{
            "kind": "ref",
            "name": "refs/heads/main",
            "before": head,
            "after": head
        }],
        "files": []
        }
    });
    fs::write(
        &pending_path,
        serde_json::to_vec_pretty(&pending).expect("serialize completed transition"),
    )
    .expect("seed completed ownership transition");
    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let transition_fix = fixed["data"]
        .as_array()
        .expect("doctor fix records")
        .iter()
        .find(|record| record["name"] == "ownership-transition")
        .expect("completed transition must have a doctor fix record");
    assert_eq!(transition_fix["recordType"], "fix");
    assert_eq!(transition_fix["ok"], true);
    assert_eq!(transition_fix["fixStatus"], "reclaimed");

    let reclaimed: Value =
        serde_json::from_slice(&fs::read(&pending_path).expect("read reclaimed pending"))
            .expect("parse reclaimed pending");
    let mut expected = pending.clone();
    expected
        .as_object_mut()
        .expect("pending object")
        .remove("transition");
    assert!(
        reclaimed == expected,
        "doctor must preserve every pending field except the completed transition marker: {reclaimed}"
    );

    let submit = fixture.run_sd(&fixture.main, &["submit", "-d", "post-transition"]);
    require_ok(submit);
}

#[test]
fn doctor_preserves_unproven_ownership_transition() {
    let fixture = DoctorRepo::new();
    fs::write(fixture.main.join(TRACKED), b"{\"setting\": false}\n")
        .expect("write transition work");
    let repository = Repository::open(&fixture.main).expect("open ownership repository");
    let before = repository
        .head()
        .expect("fixture HEAD")
        .target()
        .expect("fixture HEAD target")
        .to_string();
    let pending_path = fixture
        .main
        .join(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    fs::create_dir_all(pending_path.parent().expect("pending parent"))
        .expect("create pending directory");
    let pending = json!({
        "version": 3,
        "changelists": {
            "default": {
                "description": "<created by soda; use 'sd change' to add description>",
                "files": [],
                "createdAt": "1970-01-01T00:00:00.000Z",
                "updatedAt": "2026-11-22T00:00:00.000Z"
            }
        },
        "transition": {
            "version": 1,
            "operationId": "active-submit",
            "command": "submit",
            "args": [],
            "sourcePending": "0".repeat(64),
            "stagedPending": "1".repeat(64),
            "head": {
                "sha": before,
                "ref": "refs/heads/main"
            },
            "refs": [{
                "kind": "ref",
                "name": "refs/heads/main",
                "before": before,
                "after": "f".repeat(40)
            }],
            "files": []
        }
    });
    let pending_bytes = serde_json::to_vec_pretty(&pending).expect("serialize active transition");
    fs::write(&pending_path, &pending_bytes).expect("seed active transition");

    let diagnosis = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    let issue = diagnosis["data"]
        .as_array()
        .expect("doctor records")
        .iter()
        .find(|record| record["name"] == "ownership-transition")
        .expect("doctor must report unproven transition");
    assert_eq!(issue["ok"], false);
    assert_eq!(issue["issueKind"], "ownership-transition-unproven");

    let fix = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert_eq!(fix["ok"], true);
    assert_eq!(
        fs::read(&pending_path).expect("read preserved active transition"),
        pending_bytes,
        "doctor fix must preserve unproven transition bytes"
    );
    let submit = fixture.run_sd(&fixture.main, &["submit", "-d", "blocked"]);
    assert!(
        !submit.status.success(),
        "unproven transition must continue to block native submit"
    );
}

#[test]
fn doctor_fix_preserves_live_or_unverified_residue() {
    let fixture = DoctorRepo::new();
    let git_dir = fixture.main.join(".git");
    let index_path = git_dir.join("index");
    let index_lock = git_dir.join("index.lock");
    fs::copy(&index_path, &index_lock).expect("seed fresh Git index lock");

    let workspace = fixture.main.join(".sd");
    let sentinel = workspace.join(".lock");
    fs::write(&sentinel, b"not a lock sentinel").expect("seed invalid workspace sentinel");
    let worktree = workspace.join("worktrees").join("main");
    let canonical = worktree.join("pending.json");
    fs::write(&canonical, br#"{"version":2,"changelists":{}}"#)
        .expect("seed canonical pending state");
    let live_temp = worktree.join(format!(
        "pending.json.tmp.{}.1793388819515",
        std::process::id()
    ));
    fs::write(&live_temp, b"{ \"version\": 2 }").expect("seed live-owner atomic temp");
    fs::write(worktree.join("state.json"), b"{invalid").expect("seed invalid canonical state");
    let invalid_temp = worktree.join("state.json.tmp.4294967295.1793388819515");
    fs::write(&invalid_temp, b"{ \"version\": 1 }")
        .expect("seed temp with invalid canonical state");
    fs::write(worktree.join("extra.json"), b"{}").expect("seed extra canonical state");
    let directory_temp = worktree.join("extra.json.tmp.4294967295.1793388819515");
    fs::create_dir(&directory_temp).expect("seed nonregular temp residue");

    let fix = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    assert!(
        !fix.status.success(),
        "unverified residue must keep doctor fix unsuccessful"
    );
    assert!(index_lock.exists(), "fresh index lock must be retained");
    assert!(live_temp.exists(), "live-owner temp must be retained");
    assert!(
        invalid_temp.exists(),
        "temp with invalid canonical state must be retained"
    );
    assert!(
        directory_temp.is_dir(),
        "nonregular temp residue must be retained and reported"
    );
    assert_eq!(
        fs::read(&sentinel).expect("read retained invalid sentinel"),
        b"not a lock sentinel"
    );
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
fn doctor_reports_missing_index_stat_cache_without_changing_the_index() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open stat-cache fixture");
    let mut index = repository.index().expect("read fixture index");
    let mut entry = index
        .get_path(Path::new(TRACKED), 0)
        .expect("tracked entry");
    entry.ctime = git2::IndexTime::new(0, 0);
    entry.mtime = git2::IndexTime::new(0, 0);
    entry.file_size = 0;
    index.add(&entry).expect("erase tracked stat cache");
    index.write().expect("persist erased cache");
    let before = fs::read(repository.path().join("index")).expect("save index");
    #[cfg(windows)]
    let _busy = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(fixture.main.join(TRACKED))
            .expect("hold file contents unavailable during metadata-only diagnosis")
    };
    let audit = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    let issue = audit["data"]
        .as_array()
        .expect("doctor records")
        .iter()
        .find(|record| record["name"] == "index-stat-cache")
        .map(|record| (record["recordType"].clone(), record["action"].clone()));
    let after = fs::read(repository.path().join("index")).expect("read audited index");
    assert_eq!(
        (issue, after),
        (Some((json!("issue"), json!("run sd doctor fix"))), before)
    );
}

#[test]
fn status_refreshes_missing_clean_index_stat_cache_without_staging_content() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open stat-cache fixture");
    let mut index = repository.index().expect("read fixture index");
    let before = index
        .get_path(Path::new(TRACKED), 0)
        .expect("tracked entry");
    let mut erased = index
        .get_path(Path::new(TRACKED), 0)
        .expect("tracked entry to erase");
    erased.ctime = git2::IndexTime::new(0, 0);
    erased.mtime = git2::IndexTime::new(0, 0);
    erased.file_size = 0;
    index.add(&erased).expect("erase tracked stat cache");
    index.write().expect("persist erased cache");
    drop(index);

    let index_before =
        fs::read(fixture.main.join(".git").join("index")).expect("read index before");
    let status = require_ok(fixture.run_sd(&fixture.main, &["status", "-s"]));
    assert_eq!(status["data"]["summary"]["changed"], 0, "{status}");
    assert_eq!(
        fs::read(fixture.main.join(".git").join("index")).expect("read index after"),
        index_before,
        "status must stay strictly read-only and must not mutate .git/index"
    );
    let after = Repository::open(&fixture.main)
        .expect("reopen repository after status")
        .index()
        .expect("read index after status")
        .get_path(Path::new(TRACKED), 0)
        .expect("tracked entry after status");
    assert_eq!(after.id, before.id);
    assert_eq!(after.mtime, git2::IndexTime::new(0, 0));
    assert_eq!(after.file_size, 0);
}

#[test]
fn status_refreshes_stat_cache_without_changing_staged_content() {
    let fixture = DoctorRepo::new();
    let staged_bytes = b"staged status cache fixture\n";
    fs::write(fixture.main.join(TRACKED), staged_bytes).expect("write staged fixture");
    let repository = Repository::open(&fixture.main).expect("open staged stat-cache fixture");
    let mut index = repository.index().expect("read fixture index");
    index
        .add_path(Path::new(TRACKED))
        .expect("stage fixture content");
    index.write().expect("persist staged content");
    let staged = index
        .get_path(Path::new(TRACKED), 0)
        .expect("staged tracked entry");
    let staged_id = staged.id;
    let mut erased = index
        .get_path(Path::new(TRACKED), 0)
        .expect("staged entry to erase");
    erased.ctime = git2::IndexTime::new(0, 0);
    erased.mtime = git2::IndexTime::new(0, 0);
    erased.file_size = 0;
    index.add(&erased).expect("erase staged stat cache");
    index.write().expect("persist staged cache erasure");
    drop(index);

    let index_before =
        fs::read(fixture.main.join(".git").join("index")).expect("read index before");
    let status = require_ok(fixture.run_sd(&fixture.main, &["status", "-s"]));
    assert_eq!(status["data"]["summary"]["changed"], 1, "{status}");
    assert_eq!(
        fs::read(fixture.main.join(".git").join("index")).expect("read index after"),
        index_before,
        "status must stay strictly read-only and must not mutate .git/index"
    );
    let after = Repository::open(&fixture.main)
        .expect("reopen staged status fixture")
        .index()
        .expect("read staged status index")
        .get_path(Path::new(TRACKED), 0)
        .expect("staged entry after status");
    assert_eq!(
        after.id, staged_id,
        "status must preserve staged blob identity"
    );
    assert_eq!(after.mtime, git2::IndexTime::new(0, 0));
    assert_eq!(after.file_size, 0);
}

#[test]
fn doctor_fix_restores_clean_index_stat_cache_without_staging_content() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open stat-cache fixture");
    let mut index = repository.index().expect("read fixture index");
    let before = index
        .get_path(Path::new(TRACKED), 0)
        .expect("tracked entry");
    let mut erased = index
        .get_path(Path::new(TRACKED), 0)
        .expect("tracked entry");
    erased.ctime = git2::IndexTime::new(0, 0);
    erased.mtime = git2::IndexTime::new(0, 0);
    erased.file_size = 0;
    index.add(&erased).expect("erase tracked stat cache");
    index.write().expect("persist erased cache");
    drop(index);
    let fixed = envelope(&fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let after = Repository::open(&fixture.main)
        .expect("reopen repaired repository")
        .index()
        .expect("read repaired index")
        .get_path(Path::new(TRACKED), 0)
        .expect("repaired tracked entry");
    assert_eq!(
        (
            after.id,
            after.mode,
            after.flags,
            after.flags_extended,
            after.mtime,
            after.file_size
        ),
        (
            before.id,
            before.mode,
            before.flags,
            before.flags_extended,
            before.mtime,
            before.file_size
        ),
        "doctor fix must restore native metadata while preserving indexed content: {fixed}"
    );
}

#[test]
fn doctor_fix_reclaims_native_profile_orphans_and_then_reports_healthy() {
    let fixture = DoctorRepo::new();
    let profile = fixture.home.join(".sd");
    let orphan = profile.join("sidequests").join("merged-orphan");
    fs::create_dir_all(&orphan).expect("merged orphan residue");
    let tip = head(&fixture.main).to_string();
    let identity =
        fs::read_to_string(fixture.main.join(".sd").join("repo-id")).expect("repository identity");
    fs::write(
        profile.join("sidequests.json"),
        serde_json::to_vec(&json!({
            "version":2,
            "sidequests":{"merged-orphan":{
                "name":"merged-orphan","path":orphan,"wtName":"merged-orphan",
                "originWtName":"main","repoRoot":fixture.main,"repoIdentity":identity.trim(),
                "stream":"merged-orphan","originStream":"default","originRef":"refs/heads/main",
                "baseSha":tip,"state":"orphaned","createdAt":"fixture","mergedCommit":tip
            }}
        }))
        .expect("serialize registry"),
    )
    .expect("write native registry");
    let audit = envelope(&fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        audit["data"]
            .as_array()
            .expect("audit records")
            .iter()
            .any(|record| record["name"] == "sidequest-root"
                && record["ok"] == false
                && record["path"].as_str() == orphan.to_str()),
        "{audit}"
    );
    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        fixed["data"]
            .as_array()
            .expect("fix receipts")
            .iter()
            .any(|record| record["name"] == "sidequest-root"
                && record["recordType"] == "fix"
                && record["ok"] == true
                && record["path"].as_str() == orphan.to_str()),
        "{fixed}"
    );
    assert_eq!(
        require_ok(fixture.run_sd(&fixture.main, &["doctor"]))["data"],
        json!([])
    );
}

#[test]
fn doctor_fix_unstages_changes_with_an_exact_backup_and_preserves_worktree_and_changelists() {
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
    let index_lock = repository.path().join("index.lock");
    fs::copy(repository.path().join("index"), &index_lock).expect("seed stale index lock");
    OpenOptions::new()
        .write(true)
        .open(&index_lock)
        .expect("open stale index lock")
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )
        .expect("age stale index lock");
    let head_before = head(&fixture.main);

    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let records = fixed["data"].as_array().expect("repair records");
    assert!(
        records
            .iter()
            .any(|record| record["name"] == "git-index-lock"
                && record["recordType"] == "fix"
                && record["fixStatus"] == "removed"),
        "doctor fix must remove the stale lock in the same run: {fixed}"
    );
    for (path, state) in [
        (TRACKED, "staged-and-worktree"),
        ("added.txt", "staged"),
        ("real-edit.txt", "staged-delete"),
    ] {
        let record = records
            .iter()
            .find(|record| {
                record["name"] == "git-index-staged"
                    && record["path"] == json!(fixture.main.join(path))
            })
            .expect("each staged path has a repair record");
        assert_eq!(record["recordType"], "fix");
        assert_eq!(record["ok"], true);
        assert_eq!(record["issueKind"], state);
        assert_eq!(record["action"], "unstaged");
        assert_eq!(record["fixStatus"], "unstaged");
        let backup_path = PathBuf::from(
            record["backupPath"]
                .as_str()
                .expect("unstage record has an exact backup path"),
        );
        assert_eq!(
            fs::read(backup_path).expect("read exact index backup"),
            index_before
        );
    }
    let repaired = Repository::open(&fixture.main).expect("read repaired repository");
    let post_fix = require_ok(fixture.run_sd(&fixture.main, &["doctor"]));
    assert!(
        post_fix["data"]
            .as_array()
            .expect("post-fix records")
            .iter()
            .all(|record| record["name"] != "git-index-staged"),
        "doctor fix must leave no staged index issues: {post_fix}"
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
fn doctor_fix_preserves_staged_content_with_an_unborn_head() {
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
        .expect("issues")
        .iter()
        .find(|record| record["name"] == "git-index-staged")
        .expect("unborn staged content repair");
    assert_eq!(record["recordType"], "fix");
    assert_eq!(record["ok"], true);
    assert_eq!(record["action"], "unstaged");
    assert_eq!(
        fs::read(PathBuf::from(
            record["backupPath"].as_str().expect("unborn backup path")
        ))
        .expect("read unborn index backup"),
        index_before
    );
    assert!(
        repository
            .index()
            .expect("unborn repaired index")
            .is_empty(),
        "empty baseline must remove all staged unborn entries"
    );
    let repaired = Repository::open(&fixture.main).expect("repaired unborn repository");
    assert!(
        repaired.head().is_err(),
        "doctor must preserve the unborn HEAD"
    );
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("retained file"),
        CONTENT
    );
}

#[test]
fn doctor_fix_preserves_valid_non_utf8_index_and_index_only_content() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("open non-UTF-8 index fixture");
    fs::write(fixture.main.join(TRACKED), b"local worktree content\n")
        .expect("write local worktree content");
    let mut index = repository.index().expect("index");
    index
        .add_path(Path::new(TRACKED))
        .expect("stage local worktree content");
    let mut entry = index
        .get_path(Path::new(TRACKED), 0)
        .expect("read staged entry");
    entry.path = vec![0xff];
    index.add(&entry).expect("add a non-UTF-8 index path");
    index.write().expect("persist unreadable index state");
    let index_before =
        fs::read(fixture.main.join(".git").join("index")).expect("snapshot valid non-UTF-8 index");
    let head_before = head(&fixture.main);

    let fixed_output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    let fixed = envelope(&fixed_output);
    assert_eq!(
        fs::read(fixture.main.join(".git").join("index")).expect("preserved staged index"),
        index_before
    );
    assert!(
        fixed["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .filter(|record| record["name"] == "git-index")
            .all(|record| record["fixStatus"].as_str().unwrap_or_default() != "rebuilt"),
        "doctor fix must not rebuild an inspectable non-UTF-8 index"
    );
    assert_eq!(head(&fixture.main), head_before);
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("preserved worktree content"),
        b"local worktree content\n"
    );
}

#[test]
fn doctor_fix_rebuilds_structurally_corrupt_index() {
    let fixture = DoctorRepo::new();
    fs::write(
        fixture.main.join(".git").join("index"),
        b"not a valid git index",
    )
    .expect("write corrupt git index");
    let head_before = head(&fixture.main);
    fs::write(fixture.main.join(TRACKED), b"local worktree content\n")
        .expect("preserve local worktree content");

    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    let record = fixed["data"]
        .as_array()
        .expect("repair records")
        .iter()
        .find(|record| record["name"] == "git-index")
        .expect("git-index repair");
    assert_eq!(record["fixStatus"], "rebuilt");
    assert_eq!(head(&fixture.main), head_before);
    assert_eq!(
        fs::read(fixture.main.join(TRACKED)).expect("preserved worktree content"),
        b"local worktree content\n"
    );
    let repaired = Repository::open(&fixture.main).expect("open repaired repository");
    assert_eq!(
        repaired.index().expect("repaired index").len(),
        repaired
            .head()
            .expect("HEAD")
            .peel_to_tree()
            .expect("HEAD tree")
            .len()
    );
}

#[test]
fn doctor_fix_respects_an_existing_git_index_lock() {
    let fixture = DoctorRepo::new();
    let repository = Repository::open(&fixture.main).expect("locked fixture");
    fs::write(fixture.main.join(TRACKED), b"staged content\n").expect("edit");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(TRACKED)).expect("stage");
    let mut entry = index
        .get_path(Path::new(TRACKED), 0)
        .expect("read staged entry");
    entry.path = vec![0xff];
    index.add(&entry).expect("add a non-UTF-8 index path");
    index.write().expect("persist");
    let index_path = repository.path().join("index");
    let before = fs::read(&index_path).expect("index bytes");
    let lock_path = repository.path().join("index.lock");
    fs::write(&lock_path, b"other Git writer\n").expect("other writer lock");
    let output = fixture.run_sd(&fixture.main, &["doctor", "fix"]);
    assert_eq!(output.status.code(), Some(1));
    let result = envelope(&output);
    assert!(
        result["data"]
            .as_array()
            .expect("issues")
            .iter()
            .any(|record| record["name"] == "git-index"
                && record["ok"] == false
                && record["issueKind"] == "inspection-error"
                && record["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("locked"))),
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
fn doctor_fix_preserves_staging_only_in_the_current_linked_worktree() {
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
        .expect("issues")
        .iter()
        .find(|record| record["name"] == "git-index-staged")
        .expect("linked staged content issue");
    assert_eq!(record["recordType"], "fix");
    assert_eq!(record["ok"], true);
    assert_eq!(record["path"], json!(linked.join(TRACKED)));
    assert_eq!(
        fs::read(PathBuf::from(
            record["backupPath"].as_str().expect("linked backup path")
        ))
        .expect("read linked index backup"),
        linked_before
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
                assert_eq!(
                    record["action"],
                    "run `sd doctor fix` to back up and unstage this index path without changing worktree files"
                );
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
    let fixed = require_ok(fixture.run_sd(&fixture.main, &["doctor", "fix"]));
    assert!(
        fixed["data"]
            .as_array()
            .expect("doctor fix records")
            .iter()
            .any(|record| record["name"] == "git-index-staged"
                && record["issueKind"] == "staged"
                && record["ok"] == true
                && record["recordType"] == "fix"),
        "doctor fix must report repaired staging: {fixed}"
    );
    let backup_path = fixed["data"]
        .as_array()
        .expect("doctor fix records")
        .iter()
        .find(|record| record["name"] == "git-index-staged")
        .and_then(|record| record["backupPath"].as_str())
        .map(PathBuf::from)
        .expect("unstage backup path");
    assert_eq!(
        fs::read(backup_path).expect("read index backup"),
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
        for args in [&["doctor"][..], &["doctor", "fix"][..]] {
            let result = envelope(&fixture.run_sd(&fixture.main, args));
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
            if args == ["doctor"] {
                assert_eq!(record["ok"], false);
                assert_eq!(fs::read(&index_path).expect("read retained index"), before);
            } else {
                assert_eq!(record["ok"], true);
                assert_eq!(record["recordType"], "fix");
                assert_eq!(
                    fs::read(PathBuf::from(
                        record["backupPath"]
                            .as_str()
                            .expect("special-state backup path")
                    ))
                    .expect("read special-state backup"),
                    before
                );
            }
            assert_eq!(head(&fixture.main), before_head);
        }
        let status = require_ok(fixture.run_sd(&fixture.main, &["status"]));
        assert!(
            status["data"]["diagnostics"]
                .as_array()
                .expect("status diagnostics")
                .iter()
                .all(|entry| entry
                    .as_str()
                    .is_none_or(|text| !text.contains("Git index state is"))),
            "status must have no staged-index diagnostic after repair: {status}"
        );
    }
}

#[test]
fn doctor_fix_reattaches_default_head_without_changing_local_work() {
    let fixture = DoctorRepo::new();
    require_ok(fixture.run_sd(&fixture.main, &["stream", "create", "seed"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "switch", "default"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "delete", "seed"]));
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
    assert_eq!(output.status.code(), Some(0), "doctor fix must complete");
    assert!(
        repaired["data"]
            .as_array()
            .expect("repair records")
            .iter()
            .any(|record| record["name"] == "git-index-staged"
                && record["issueKind"] == "staged-and-worktree"
                && record["ok"] == true
                && record["recordType"] == "fix"),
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
            .expect("reopen repaired repository")
            .index()
            .expect("repaired index")
            .get_path(Path::new("real-edit.txt"), 0)
            .expect("restored tracked entry")
            .id,
        repository
            .head()
            .expect("repaired HEAD")
            .peel_to_tree()
            .expect("HEAD tree")
            .get_path(Path::new("real-edit.txt"))
            .expect("HEAD tracked entry")
            .id()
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
    require_ok(fixture.run_sd(&fixture.main, &["stream", "create", "seed"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "switch", "default"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "delete", "seed"]));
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
    require_ok(fixture.run_sd(&fixture.main, &["stream", "create", "seed"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "switch", "default"]));
    require_ok(fixture.run_sd(&fixture.main, &["stream", "delete", "seed"]));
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

#[cfg(windows)]
#[test]
fn phantom_classification_reads_candidates_without_opening_clean_files() {
    use std::os::windows::fs::OpenOptionsExt;

    let fixture = DoctorRepo::new();
    let raw = Repository::open(&fixture.main).expect("open candidate fixture");
    fs::write(fixture.main.join("clean.txt"), "unchanged\n").expect("write clean tracked file");
    let mut index = raw.index().expect("read candidate fixture index");
    index
        .add_path(Path::new("clean.txt"))
        .expect("stage clean file");
    index.write().expect("persist clean file stat metadata");
    let tree = raw
        .find_tree(index.write_tree().expect("write candidate fixture tree"))
        .expect("read candidate fixture tree");
    let parent = raw
        .head()
        .expect("candidate fixture HEAD")
        .peel_to_commit()
        .expect("candidate fixture parent");
    let signature = parent.author();
    raw.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "clean file",
        &tree,
        &[&parent],
    )
    .expect("commit clean tracked file");
    fixture.seed_phantom();
    fs::write(fixture.main.join("real-edit.txt"), "keep this edit\n")
        .expect("seed real candidate alongside phantom");
    let busy = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.main.join("clean.txt"))
        .expect("hold unchanged tracked content unavailable");
    let repository = GitRepository::discover(&fixture.main).expect("discover phantom fixture");
    let result =
        soda_rs::reconcile::phantom_dirty_paths(&repository).map_err(|error| error.to_string());
    drop(busy);
    assert_eq!(
        result,
        Ok(vec![TRACKED.to_owned()]),
        "phantom classification must compare only modified candidates and retain real edits"
    );
}
