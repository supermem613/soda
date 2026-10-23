use git2::{Commit, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct RunResult {
    status: i32,
    stdout: String,
    stderr: String,
}

struct StateRepo {
    root: PathBuf,
    cwd: PathBuf,
    home: PathBuf,
}

impl StateRepo {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "soda-runtime-state-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let cwd = root.join("repo");
        let home = root.join("home");
        fs::create_dir_all(&cwd).expect("create runtime-state repository");
        fs::create_dir_all(&home).expect("create runtime-state home");
        fs::write(home.join("empty.gitconfig"), "").expect("write isolated Git config");

        let repository =
            Repository::init_opts(&cwd, RepositoryInitOptions::new().initial_head("main"))
                .expect("initialize runtime-state repository");
        {
            let mut config = repository.config().expect("open runtime-state Git config");
            config
                .set_str("user.name", "Soda Contract")
                .expect("set runtime-state author name");
            config
                .set_str("user.email", "soda-contract@example.invalid")
                .expect("set runtime-state author email");
            config
                .set_str("core.autocrlf", "false")
                .expect("disable runtime-state autocrlf");
        }
        commit_path(&repository, "tracked.txt", "base\n", "runtime-state base\n");

        Self { root, cwd, home }
    }

    fn run_sd(&self, args: &[&str]) -> RunResult {
        let config = self.home.join("empty.gitconfig");
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(&self.cwd)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_SYSTEM", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()
            .expect("invoke Rust CLI for runtime-state");
        RunResult {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("runtime-state stdout must be UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("runtime-state stderr must be UTF-8"),
        }
    }

    fn write(&self, rel: &str, content: &str) {
        fs::write(self.cwd.join(rel), content).expect("write runtime-state worktree file");
    }

    fn head(&self) -> String {
        Repository::open(&self.cwd)
            .expect("open runtime-state repository")
            .head()
            .expect("read runtime-state HEAD")
            .target()
            .expect("runtime-state HEAD has a target")
            .to_string()
    }

    fn durable_state(&self) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        collect_files(&self.cwd.join(".sd"), ".sd", &mut files);
        files.insert("HEAD".to_owned(), self.head());
        files
    }

    fn logical_state(&self) -> Value {
        let repository = Repository::open(&self.cwd).expect("open runtime-state repository");
        let mut options = git2::StatusOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true);
        let statuses = repository
            .statuses(Some(&mut options))
            .expect("read runtime-state Git status");
        let git_status = statuses
            .iter()
            .map(|entry| {
                json!({
                    "path": entry.path().expect("runtime-state status path"),
                    "status": entry.status().bits(),
                })
            })
            .collect::<Vec<_>>();
        let mut tracked_worktree_files = BTreeMap::new();
        for entry in statuses.iter() {
            if entry.status().contains(git2::Status::WT_MODIFIED) {
                let path = entry.path().expect("runtime-state tracked status path");
                tracked_worktree_files.insert(
                    path.to_owned(),
                    fs::read(self.cwd.join(path)).expect("read runtime-state tracked file"),
                );
            }
        }
        let workspace_root = self.cwd.join(".sd");
        let worktree_entries = fs::read_dir(workspace_root.join("worktrees"))
            .expect("read runtime-state workspace worktrees")
            .map(|entry| entry.expect("read runtime-state workspace worktree entry"))
            .filter(|entry| {
                entry
                    .file_type()
                    .expect("read runtime-state workspace worktree entry type")
                    .is_dir()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            worktree_entries.len(),
            1,
            "runtime-state workspace must have exactly one worktree"
        );
        let worktree_root = worktree_entries
            .into_iter()
            .next()
            .expect("runtime-state workspace worktree");
        let read_json = |path: &Path, label: &str| -> Value {
            let text = fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("{label} {}: {error}", path.display()));
            serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("parse {label} {}: {error}", path.display()))
        };
        let workspace = json!({
            "repoMeta": read_json(
                &workspace_root.join("meta.json"),
                "read runtime-state repository metadata"
            ),
            "repoIdentity": fs::read_to_string(workspace_root.join("repo-id"))
                .expect("read runtime-state repository identity")
                .trim()
                .to_owned(),
            "pending": read_json(
                &worktree_root.path().join("pending.json"),
                "read runtime-state pending state"
            ),
            "state": read_json(
                &worktree_root.path().join("state.json"),
                "read runtime-state worktree state"
            ),
        });
        fn canonicalize_workspace_paths(value: &mut Value, cwd: &Path) {
            match value {
                Value::Object(object) => {
                    for (key, value) in object.iter_mut() {
                        if key == "workspacePath" {
                            if let Value::String(path) = value {
                                if Path::new(path.as_str()).is_relative() {
                                    *path = cwd.join(path.as_str()).to_string_lossy().into_owned();
                                }
                            }
                        } else {
                            canonicalize_workspace_paths(value, cwd);
                        }
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        canonicalize_workspace_paths(value, cwd);
                    }
                }
                _ => {}
            }
        }
        let mut workspace = workspace;
        canonicalize_workspace_paths(&mut workspace, &self.cwd);
        json!({
            "head": self.head(),
            "gitStatus": git_status,
            "trackedWorktreeFiles": tracked_worktree_files,
            "workspace": workspace,
        })
    }
}

impl Drop for StateRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn commit_path(repository: &Repository, rel: &str, content: &str, message: &str) {
    let workdir = repository
        .workdir()
        .expect("runtime-state repository has a workdir");
    fs::write(workdir.join(rel), content).expect("write runtime-state seed file");
    let mut index = repository.index().expect("open runtime-state index");
    index
        .add_path(Path::new(rel))
        .expect("stage runtime-state seed file");
    index.write().expect("write runtime-state index");
    let tree_id = index.write_tree().expect("write runtime-state tree");
    let tree = repository
        .find_tree(tree_id)
        .expect("open runtime-state tree");
    let signature = Signature::new(
        "Soda Contract",
        "soda-contract@example.invalid",
        &Time::new(1_700_000_000, 0),
    )
    .expect("create runtime-state signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<&Commit> = parent.as_ref().into_iter().collect();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .expect("commit runtime-state seed");
}

fn collect_files(dir: &Path, prefix: &str, files: &mut BTreeMap<String, String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries {
        let entry = entry.expect("read runtime-state directory entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = format!("{prefix}/{name}");
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, &relative, files);
        } else {
            let bytes = fs::read(&path).expect("read runtime-state file");
            files.insert(relative, format!("{:x}", md5ish(&bytes)));
        }
    }
}

fn md5ish(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn require_ok(result: RunResult, label: &str) -> RunResult {
    assert_eq!(
        result.status, 0,
        "{label} failed\nstdout:\n{}\nstderr:\n{}",
        result.stdout, result.stderr
    );
    result
}

fn parse_json(stdout: &str) -> Value {
    serde_json::from_str(stdout).unwrap_or_else(|err| panic!("parse JSON: {err}\n{stdout}"))
}

fn opened_file_cl(opened: &Value, path: &str) -> Option<String> {
    let changelists = opened["data"]["changelists"].as_array()?;
    for changelist in changelists {
        let files = changelist["files"].as_array()?;
        if files.iter().any(|file| file["path"] == path) {
            return changelist["cl"].as_str().map(str::to_owned);
        }
    }
    None
}

fn normalize_runtime_state(value: &mut Value, repo: &StateRepo) {
    match value {
        Value::Object(object) => {
            for (key, value) in object.iter_mut() {
                if key == "timingMs" {
                    *value = json!("<timingMs>");
                } else if key == "repoIdentity" {
                    *value = json!("<repo-identity>");
                } else if key == "worktree" {
                    *value = json!("<worktree>");
                } else if matches!(
                    key.as_str(),
                    "createdAt" | "updatedAt" | "openedAt" | "lastReconcileAt" | "lastUsed"
                ) {
                    *value = json!("<timestamp>");
                } else {
                    normalize_runtime_state(value, repo);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                normalize_runtime_state(value, repo);
            }
        }
        Value::String(text) => {
            if text == "0.50.4" {
                *text = "<cli-version>".to_owned();
                return;
            }
            let mut normalized = text.clone();
            for path in [
                repo.cwd.to_string_lossy().as_ref(),
                repo.root.to_string_lossy().as_ref(),
            ] {
                normalized = normalized.replace(path, "<machine-path>");
                normalized = normalized.replace(&path.replace('\\', "/"), "<machine-path>");
            }
            *text = normalized;
        }
        _ => {}
    }
}

fn normalized_runtime_state(mut value: Value, repo: &StateRepo) -> Value {
    if let Value::Object(object) = &mut value {
        object.remove("timingMs");
    }
    normalize_runtime_state(&mut value, repo);
    value
}

// Original runtime_state_differential.rs obligations:
// typescript-writes-rust-reads: TS writer, then both CLIs read equal status/opened
//   plus equal logical snapshot (head, gitStatus, trackedWorktreeFiles, workspace).
// rust-writes-typescript-reads: same with a Rust writer.
// typescript-starts-rust-continues / rust-starts-typescript-continues: writer then
//   the other CLI continues with a second changelist; both CLIs still agree.
// invalid_commands_fail_before_durable_state_mutation: TS and Rust invalid assign
//   fail without durable mutation, and failure envelopes match.
// Current positive Rust-only coverage:
// rust_init_change_assign_persists_opened_changelist covers writer-side
//   init/change/assign, status envelope, opened cl, and meta.json.
// rust_restart_continuation_keeps_both_changelists covers continuer-side both CLs
//   inside one binary.
// captured_runtime_state_handoffs_match_typescript_reference covers all four
//   captured cross-runtime handoffs with Rust-only replay and logical snapshots.
// invalid_assign_fails_before_durable_state_mutation checks the captured failure
//   envelope and proves invalid assign does not mutate Git or durable state.
// archived_runtime_state_oracle_files_remain is preservation only.

#[test]
fn archived_runtime_state_oracle_files_remain() {
    // Preservation only. This is not a replacement for the four original
    // cross-runtime scenarios in runtime_state_differential.rs.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/retired-oracle");
    for relative in [
        "runtime_state_differential.rs",
        "support/differential.rs",
        "fixtures/runtime_state_cases.json",
        "fixtures/typescript_reference_manifest.json",
    ] {
        assert!(
            root.join(relative).is_file(),
            "archived runtime-state oracle missing: {relative}"
        );
    }
}

#[test]
fn rust_init_change_assign_persists_opened_changelist() {
    let repo = StateRepo::new();
    require_ok(repo.run_sd(&["init"]), "init");
    repo.write("tracked.txt", "changed\n");
    require_ok(repo.run_sd(&["change", "parity"]), "change parity");
    require_ok(
        repo.run_sd(&["assign", "-c", "parity", "tracked.txt"]),
        "assign tracked.txt",
    );

    let status = require_ok(repo.run_sd(&["status"]), "status");
    let status_json = parse_json(&status.stdout);
    assert_eq!(status_json["ok"], true);
    assert_eq!(status_json["command"], "status");
    assert_eq!(status_json["data"]["summary"]["initialized"], true);

    let opened = require_ok(repo.run_sd(&["opened"]), "opened");
    let opened_json = parse_json(&opened.stdout);
    assert_eq!(
        opened_file_cl(&opened_json, "tracked.txt").as_deref(),
        Some("parity"),
        "opened must keep tracked.txt on parity\n{}",
        opened.stdout
    );
    assert!(
        repo.cwd.join(".sd").join("meta.json").is_file(),
        "workspace meta.json must exist after init/change/assign"
    );
    assert_eq!(
        repo.head().len(),
        40,
        "repository-state HEAD must remain a 40-character object id"
    );
}

#[test]
fn rust_restart_continuation_keeps_both_changelists() {
    let repo = StateRepo::new();
    require_ok(repo.run_sd(&["init"]), "init");
    repo.write("tracked.txt", "changed\n");
    require_ok(repo.run_sd(&["change", "parity"]), "change parity");
    require_ok(
        repo.run_sd(&["assign", "-c", "parity", "tracked.txt"]),
        "assign tracked.txt",
    );
    repo.write("continued.txt", "continued\n");
    require_ok(
        repo.run_sd(&["change", "continuation"]),
        "change continuation",
    );
    require_ok(
        repo.run_sd(&["assign", "-c", "continuation", "continued.txt"]),
        "assign continued.txt",
    );

    let opened = require_ok(repo.run_sd(&["opened"]), "opened");
    let opened_json = parse_json(&opened.stdout);
    assert_eq!(
        opened_file_cl(&opened_json, "tracked.txt").as_deref(),
        Some("parity"),
        "continuation must keep tracked.txt on parity\n{}",
        opened.stdout
    );
    assert_eq!(
        opened_file_cl(&opened_json, "continued.txt").as_deref(),
        Some("continuation"),
        "continuation must keep continued.txt on continuation\n{}",
        opened.stdout
    );
}

#[test]
fn captured_runtime_state_handoffs_match_typescript_reference() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/runtime_state_interoperability.json"))
            .expect("parse captured runtime-state fixture");
    let scenarios = fixture["scenarios"]
        .as_array()
        .expect("captured runtime-state scenarios must be an array");
    let expected_ids = [
        "typescript-writes-rust-reads",
        "rust-writes-typescript-reads",
        "typescript-starts-rust-continues",
        "rust-starts-typescript-continues",
    ];
    let actual_ids = scenarios
        .iter()
        .map(|scenario| {
            scenario["id"]
                .as_str()
                .expect("captured runtime-state scenario id must be a string")
        })
        .collect::<Vec<_>>();
    assert_eq!(actual_ids, expected_ids);

    for scenario in scenarios {
        let id = scenario["id"]
            .as_str()
            .expect("captured runtime-state scenario id must be a string");
        let continuation = matches!(
            id,
            "typescript-starts-rust-continues" | "rust-starts-typescript-continues"
        );
        let repo = StateRepo::new();
        require_ok(repo.run_sd(&["init"]), id);
        repo.write("tracked.txt", "changed\n");
        require_ok(repo.run_sd(&["change", "parity"]), id);
        require_ok(repo.run_sd(&["assign", "-c", "parity", "tracked.txt"]), id);
        if continuation {
            repo.write("continued.txt", "continued\n");
            require_ok(repo.run_sd(&["change", "continuation"]), id);
            require_ok(
                repo.run_sd(&["assign", "-c", "continuation", "continued.txt"]),
                id,
            );
        }

        let status = parse_json(&require_ok(repo.run_sd(&["status"]), id).stdout);
        let opened = parse_json(&require_ok(repo.run_sd(&["opened"]), id).stdout);
        let expected_status = scenario["status"].clone();
        let mut expected_opened = scenario["opened"].clone();
        for changelist in expected_opened["data"]["changelists"]
            .as_array_mut()
            .expect("captured opened changelists must be an array")
        {
            let owner = changelist["cl"]
                .as_str()
                .expect("captured opened changelist owner must be a string")
                .to_owned();
            for file in changelist["files"]
                .as_array_mut()
                .expect("captured opened files must be an array")
            {
                file["cl"] = json!(owner);
            }
        }
        assert_eq!(
            normalized_runtime_state(status, &repo),
            normalized_runtime_state(expected_status, &repo),
            "{id} status envelope differs from the captured TypeScript reader"
        );
        assert_eq!(
            normalized_runtime_state(opened.clone(), &repo),
            normalized_runtime_state(expected_opened, &repo),
            "{id} opened envelope differs from the captured TypeScript reader"
        );
        assert_eq!(
            normalized_runtime_state(repo.logical_state(), &repo),
            normalized_runtime_state(scenario["state"].clone(), &repo),
            "{id} logical runtime state differs from the captured TypeScript snapshot"
        );

        if continuation {
            assert_eq!(
                opened_file_cl(&opened, "tracked.txt").as_deref(),
                Some("parity"),
                "{id} must retain the parity changelist"
            );
            assert_eq!(
                opened_file_cl(&opened, "continued.txt").as_deref(),
                Some("continuation"),
                "{id} must retain the continuation changelist"
            );
        }
    }
}

#[test]
fn invalid_assign_fails_before_durable_state_mutation() {
    let repo = StateRepo::new();
    require_ok(repo.run_sd(&["init"]), "init");
    let before_durable = repo.durable_state();
    let git_status_snapshot = || {
        let repository = Repository::open(&repo.cwd).expect("open runtime-state repository");
        let mut options = git2::StatusOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true);
        let statuses = repository
            .statuses(Some(&mut options))
            .expect("read runtime-state Git status");
        let snapshot = statuses
            .iter()
            .map(|entry| {
                (
                    entry.path().expect("runtime-state status path").to_owned(),
                    entry.status().bits(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        snapshot
    };
    let before_git_status = git_status_snapshot();
    let before_tracked = fs::read(repo.cwd.join("tracked.txt"))
        .expect("read runtime-state tracked file before invalid assign");
    let invalid = repo.run_sd(&["assign"]);
    let expected = parse_json(include_str!("fixtures/invalid_assign_failure.json"));
    assert_eq!(
        i64::from(invalid.status),
        expected["exitCode"].as_i64().expect("fixture exitCode"),
        "invalid assign exit code differs from the captured TypeScript result"
    );
    assert_eq!(
        invalid.stderr,
        expected["stderr"]
            .as_str()
            .expect("fixture stderr must be a string"),
        "invalid assign stderr differs from the captured TypeScript result"
    );
    let mut envelope = parse_json(&invalid.stdout);
    if let Value::Object(object) = &mut envelope {
        object.remove("timingMs");
    }
    assert_eq!(
        envelope, expected["envelope"],
        "invalid assign envelope differs from the captured TypeScript result"
    );
    assert_eq!(
        git_status_snapshot(),
        before_git_status,
        "invalid assign must not mutate Git status"
    );
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt"))
            .expect("read runtime-state tracked file after invalid assign"),
        before_tracked,
        "invalid assign must not mutate tracked worktree bytes"
    );
    assert_eq!(
        repo.durable_state(),
        before_durable,
        "invalid assign must not mutate durable .sd or HEAD"
    );
}

#[test]
fn invalid_doctor_inputs_preserve_worktree_and_workspace() {
    let repo = StateRepo::new();
    require_ok(repo.run_sd(&["init"]), "init");
    repo.write("tracked.txt", "keep this edit\n");
    let before = repo.durable_state();
    for (args, error) in [
        (
            vec!["doctor", "bogus"],
            "soda: usage: sd doctor [fix [-p <user-hook-directory> -o <external-backup>]]",
        ),
        (
            vec!["doctor", "fix", "extra"],
            "soda: too many arguments for 'doctor'. Expected 1 arguments but got 2.",
        ),
    ] {
        let result = repo.run_sd(&args);
        let envelope = parse_json(&result.stdout);
        assert_eq!(result.status, 1, "invalid doctor input must fail");
        assert_eq!(envelope["ok"], false, "invalid input must report failure");
        assert_eq!(envelope["error"], error, "invalid input diagnostic");
        assert_eq!(
            repo.durable_state(),
            before,
            "invalid doctor input must preserve workspace state and HEAD"
        );
        assert_eq!(
            fs::read_to_string(repo.cwd.join("tracked.txt")).expect("read retained doctor edit"),
            "keep this edit\n",
            "invalid doctor input must preserve worktree content"
        );
    }
}

#[test]
fn doctor_fix_executes_recommended_repairs_and_preserves_real_edits() {
    let repo = StateRepo::new();
    let repository = Repository::open(&repo.cwd).expect("open doctor repair repository");
    commit_path(
        &repository,
        "real-edit.txt",
        "original\n",
        "doctor repair base\n",
    );
    require_ok(repo.run_sd(&["init"]), "init");
    // A metadata repair also restores excludes, hiding this fixture's targeted repair record.
    let meta_path = repo.cwd.join(".sd").join("meta.json");
    let mut meta =
        parse_json(&fs::read_to_string(&meta_path).expect("read doctor fixture metadata"));
    meta["repoPath"] = json!(repo.cwd);
    fs::write(
        meta_path,
        serde_json::to_vec(&meta).expect("serialize doctor fixture metadata"),
    )
    .expect("keep doctor fixture metadata consistent with its repository path");
    let exclude = repository.path().join("info").join("exclude");
    fs::write(&exclude, "# retained exclude comment\n")
        .expect("remove the workspace exclude to reproduce a recorded doctor finding");
    repo.write("real-edit.txt", "keep this edit\n");
    let head = repo.head();

    let diagnosis = parse_json(&repo.run_sd(&["doctor"]).stdout);
    let issues = diagnosis["data"]
        .as_array()
        .expect("doctor diagnosis must contain health records");
    assert!(
        issues.iter().any(|record| {
            record["issueKind"] == "workspace-exclude" && record["action"] == "run `sd doctor fix`"
        }),
        "fixture must reproduce the recorded workspace-exclude diagnosis\n{diagnosis}"
    );

    let repair = require_ok(repo.run_sd(&["doctor", "fix"]), "doctor fix");
    let repaired = parse_json(&repair.stdout);
    let records = repaired["data"]
        .as_array()
        .expect("doctor fix must contain repair records");
    assert!(
        records.iter().any(|record| {
            record["recordType"] == "fix"
                && record["issueKind"] == "workspace-exclude"
                && record["ok"] == true
        }),
        "the recommended command must report the workspace repair\n{repaired}"
    );
    assert_eq!(
        fs::read_to_string(exclude).expect("read repaired workspace exclude"),
        "# retained exclude comment\n/.sd/\n",
        "doctor fix must restore the workspace exclude and retain existing content"
    );
    assert_eq!(
        fs::read_to_string(repo.cwd.join("real-edit.txt")).expect("read retained real edit"),
        "keep this edit\n",
        "doctor fix must preserve real content changes"
    );
    assert_eq!(repo.head(), head, "doctor fix must preserve HEAD");
}

#[test]
fn status_file_types_preserve_opened_types_from_fixture() {
    let repo = StateRepo::new();
    require_ok(repo.run_sd(&["init"]), "init");
    repo.write("opened-text.txt", "opened text\n");
    fs::write(repo.cwd.join("opened-binary.bin"), [0_u8, 1, 2, 255])
        .expect("write runtime-state binary file");
    require_ok(
        repo.run_sd(&["change", "opened-types"]),
        "change opened-types",
    );
    require_ok(
        repo.run_sd(&["assign", "-c", "opened-types", "opened-text.txt"]),
        "assign opened-text.txt",
    );
    require_ok(
        repo.run_sd(&["assign", "-c", "opened-types", "opened-binary.bin"]),
        "assign opened-binary.bin",
    );

    let fixture: Value = serde_json::from_str(include_str!("fixtures/status_file_types.json"))
        .expect("parse status file-types fixture");
    let status = require_ok(repo.run_sd(&["status"]), "status");
    let status_json = parse_json(&status.stdout);
    let files = status_json["data"]["files"]
        .as_array()
        .expect("status files must be an array");
    let mut types = BTreeMap::new();
    for file in files {
        let path = file["path"]
            .as_str()
            .expect("status file path must be a string");
        let file_type = file["type"]
            .as_str()
            .expect("status file type must be a string");
        types.insert(path.to_owned(), file_type.to_owned());
    }

    assert_eq!(
        types.get("opened-text.txt").map(String::as_str),
        fixture["opened"]["text"].as_str(),
        "opened text type must match the captured TypeScript fixture\n{}",
        status.stdout
    );
    assert_eq!(
        types.get("opened-binary.bin").map(String::as_str),
        fixture["opened"]["binary"].as_str(),
        "opened binary type must match the captured TypeScript fixture\n{}",
        status.stdout
    );
}

#[test]
fn range_unsubmit_revert_preserves_only_real_edits() {
    let repo = StateRepo::new();
    let repository = Repository::open(&repo.cwd).expect("open runtime-state repository");
    commit_path(
        &repository,
        "keep.txt",
        "keep base\n",
        "runtime-state keep base\n",
    );

    let upstream_path = repo.root.join("remote");
    Repository::clone(
        repo.cwd
            .to_str()
            .expect("runtime-state repository path must be UTF-8"),
        &upstream_path,
    )
    .expect("clone runtime-state upstream");
    let mut config = repository.config().expect("open runtime-state Git config");
    config
        .set_str(
            "remote.origin.url",
            upstream_path
                .to_str()
                .expect("runtime-state upstream path must be UTF-8"),
        )
        .expect("set runtime-state upstream URL");
    config
        .set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
        .expect("set runtime-state upstream fetch refspec");
    config
        .set_str("branch.main.remote", "origin")
        .expect("set runtime-state branch remote");
    config
        .set_str("branch.main.merge", "refs/heads/main")
        .expect("set runtime-state branch merge ref");

    let tracked_modes = |repository: &Repository| {
        let head = repository
            .head()
            .expect("read runtime-state HEAD")
            .peel_to_commit()
            .expect("peel runtime-state HEAD")
            .tree()
            .expect("read runtime-state HEAD tree");
        let head_mode = head
            .get_path(Path::new("tracked.txt"))
            .expect("tracked.txt must exist in runtime-state HEAD")
            .filemode() as u32;
        let index = repository.index().expect("open runtime-state index");
        let index_mode = index
            .get_path(Path::new("tracked.txt"), 0)
            .expect("tracked.txt must exist in runtime-state index")
            .mode;
        (head_mode, index_mode)
    };
    let before_modes = tracked_modes(&repository);
    assert_eq!(
        before_modes,
        (0o100644, 0o100644),
        "tracked.txt must start with regular-file HEAD and index modes"
    );

    require_ok(repo.run_sd(&["init"]), "init");
    repo.write("tracked.txt", "first edit\n");
    require_ok(
        repo.run_sd(&["submit", "-d", "first edit"]),
        "submit first edit",
    );
    repo.write("tracked.txt", "second edit\n");
    require_ok(
        repo.run_sd(&["submit", "-d", "second edit"]),
        "submit second edit",
    );

    let unsubmit = require_ok(repo.run_sd(&["unsubmit", "-a"]), "unsubmit all");
    let unsubmit_json = parse_json(&unsubmit.stdout);
    let changelist = unsubmit_json["data"]["changelist"]
        .as_str()
        .expect("unsubmit must return its changelist string");

    repo.write("keep.txt", "keep real edit\n");
    require_ok(
        repo.run_sd(&["revert", "-c", changelist, "-a"]),
        "revert unsubmit changelist",
    );
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt")).expect("read restored tracked.txt"),
        b"base\n",
        "reverting the unsubmit changelist must restore tracked.txt base bytes"
    );
    assert_eq!(
        fs::read(repo.cwd.join("keep.txt")).expect("read retained keep.txt"),
        b"keep real edit\n",
        "reverting the unsubmit changelist must preserve keep.txt real edit"
    );
    let after_modes = tracked_modes(&Repository::open(&repo.cwd).expect("reopen repository"));
    assert_eq!(
        after_modes, before_modes,
        "reverting the unsubmit changelist must preserve tracked.txt HEAD and index modes"
    );
    assert_eq!(
        after_modes,
        (0o100644, 0o100644),
        "tracked.txt must retain regular-file HEAD and index modes"
    );

    let status = require_ok(
        repo.run_sd(&["status"]),
        "status after range-unsubmit revert",
    );
    let status_json = parse_json(&status.stdout);
    let paths = status_json["data"]["files"]
        .as_array()
        .expect("status files must be an array")
        .iter()
        .map(|file| {
            file["path"]
                .as_str()
                .expect("status file path must be a string")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        vec!["keep.txt"],
        "range-unsubmit revert must preserve only the unrelated real edit"
    );
    assert_eq!(status_json["data"]["summary"]["changed"], 1);
    assert_eq!(status_json["data"]["summary"]["opened"], 1);

    require_ok(repo.run_sd(&["revert", "keep.txt"]), "revert keep.txt");
    let clean_status = require_ok(repo.run_sd(&["status"]), "status after keep.txt revert");
    let clean_status_json = parse_json(&clean_status.stdout);
    assert_eq!(clean_status_json["data"]["summary"]["clean"], true);
    assert_eq!(clean_status_json["data"]["summary"]["changed"], 0);
    assert_eq!(clean_status_json["data"]["summary"]["opened"], 0);
}
