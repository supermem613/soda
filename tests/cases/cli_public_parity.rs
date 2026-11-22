use git2::{Commit, Oid, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct RunResult {
    status: i32,
    stdout: String,
    stderr: String,
}

struct PublicRepo {
    root: PathBuf,
    cwd: PathBuf,
    home: PathBuf,
    first_commit: Oid,
}

struct GitSnapshot {
    head: Oid,
    index: Vec<u8>,
    worktree: BTreeMap<String, Option<Vec<u8>>>,
}

impl PublicRepo {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("soda-public-parity-{}", uuid::Uuid::new_v4()));
        let cwd = root.join("repo");
        let home = root.join("home");
        fs::create_dir_all(&cwd).expect("create public-parity repository");
        fs::create_dir_all(&home).expect("create public-parity home");
        fs::write(home.join("empty.gitconfig"), "").expect("write isolated Git config");

        let repository =
            Repository::init_opts(&cwd, RepositoryInitOptions::new().initial_head("main"))
                .expect("initialize public-parity repository");
        {
            let mut config = repository.config().expect("open public-parity Git config");
            config
                .set_str("user.name", "Soda Contract")
                .expect("set public-parity author name");
            config
                .set_str("user.email", "soda-contract@example.invalid")
                .expect("set public-parity author email");
            config
                .set_str("core.autocrlf", "false")
                .expect("disable public-parity autocrlf");
        }
        let first_commit = seed_initial_commit(&repository);
        let fixture = Self {
            root,
            cwd,
            home,
            first_commit,
        };
        require_ok(&fixture.run_sd(&["init"]), "initialize sd");
        fixture
    }

    fn run_sd(&self, args: &[&str]) -> RunResult {
        self.run_sd_from(&self.cwd, args)
    }

    fn run_sd_from(&self, cwd: &Path, args: &[&str]) -> RunResult {
        let config = self.home.join("empty.gitconfig");
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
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
            .expect("invoke native public CLI");
        RunResult {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("public CLI stdout must be UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("public CLI stderr must be UTF-8"),
        }
    }

    fn add_remote_branch(&self, remote: &str, branch: &str) -> Oid {
        let remote_path = self.root.join(format!("{remote}.git"));
        let remote_repository =
            Repository::init_bare(&remote_path).expect("initialize public-parity bare remote");
        let blob = remote_repository
            .blob(b"incoming-only\n")
            .expect("write public-parity remote blob");
        let mut builder = remote_repository
            .treebuilder(None)
            .expect("create public-parity remote tree builder");
        builder
            .insert("incoming-only.txt", blob, 0o100644)
            .expect("insert public-parity remote tree entry");
        let tree_id = builder.write().expect("write public-parity remote tree");
        let tree = remote_repository
            .find_tree(tree_id)
            .expect("open public-parity remote tree");
        let signature = fixture_signature();
        let incoming = remote_repository
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                "public-parity incoming",
                &tree,
                &[],
            )
            .expect("create public-parity remote commit");
        Repository::open(&self.cwd)
            .expect("open public-parity repository for remote")
            .remote(
                remote,
                remote_path
                    .to_str()
                    .expect("public-parity remote path is UTF-8"),
            )
            .expect("configure public-parity remote");
        incoming
    }

    fn expected_git_add_blob(&self, path: &str) -> Oid {
        let repository = Repository::open(&self.cwd).expect("open Git-add oracle repository");
        let scratch_index = repository.path().join("parity-expected.index");
        let config = self.home.join("empty.gitconfig");
        let mut expected = String::new();
        for args in [
            vec!["read-tree".to_owned(), "HEAD".to_owned()],
            vec!["add".to_owned(), "--".to_owned(), path.to_owned()],
            vec!["rev-parse".to_owned(), format!(":{path}")],
        ] {
            let output = Command::new("git")
                .current_dir(&self.cwd)
                .env("HOME", &self.home)
                .env("USERPROFILE", &self.home)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_SYSTEM", &config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_INDEX_FILE", &scratch_index)
                .args(&args)
                .output()
                .expect("run isolated Git-add oracle");
            assert!(
                output.status.success(),
                "Git-add oracle {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            expected = String::from_utf8(output.stdout).expect("Git-add oracle stdout is UTF-8");
        }
        fs::remove_file(scratch_index).expect("remove Git-add oracle scratch index");
        Oid::from_str(expected.trim()).expect("Git-add oracle returned a blob OID")
    }

    fn seed_second_commit(&self) {
        let repository =
            Repository::open(&self.cwd).expect("open public-parity repository for second commit");
        write_worktree_file(&self.cwd, "tracked.txt", "current\n");
        fs::remove_file(self.cwd.join("old-only.txt"))
            .expect("remove public-parity historical-only file");
        write_worktree_file(&self.cwd, "new-only.txt", "new\n");

        let mut index = repository
            .index()
            .expect("open public-parity index for second commit");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("stage public-parity current tracked file");
        index
            .remove_path(Path::new("old-only.txt"))
            .expect("remove public-parity historical-only index entry");
        index
            .add_path(Path::new("new-only.txt"))
            .expect("stage public-parity new file");
        index
            .write()
            .expect("write public-parity second-commit index");
        commit_index(&repository, "public-parity current", "second commit");
    }

    fn seed_crlf_lines(&self) {
        let repository = Repository::open(&self.cwd).expect("open CRLF line fixture repository");
        repository
            .config()
            .expect("open CRLF line fixture config")
            .set_str("core.autocrlf", "true")
            .expect("enable CRLF line fixture conversion");
        write_worktree_file(
            &self.cwd,
            "tracked.txt",
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n",
        );
        let mut index = repository.index().expect("open CRLF line fixture index");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("stage CRLF line fixture");
        index.write().expect("write CRLF line fixture index");
        commit_index(&repository, "CRLF lines", "CRLF line fixture");
    }

    fn git_snapshot(&self) -> GitSnapshot {
        let repository =
            Repository::open(&self.cwd).expect("open public-parity repository snapshot");
        let worktree = [
            "tracked.txt",
            "old-only.txt",
            "new-only.txt",
            "nested/child.txt",
        ]
        .into_iter()
        .map(|path| (path.to_owned(), fs::read(self.cwd.join(path)).ok()))
        .collect();
        let head = repository
            .head()
            .expect("read public-parity snapshot HEAD")
            .target()
            .expect("public-parity snapshot HEAD has a target");
        GitSnapshot {
            head,
            index: fs::read(repository.path().join("index"))
                .expect("read public-parity index bytes"),
            worktree,
        }
    }

    fn pending_path(&self) -> PathBuf {
        let worktrees = self.cwd.join(".sd").join("worktrees");
        let entries = fs::read_dir(&worktrees)
            .expect("read public-parity workspace worktrees")
            .map(|entry| entry.expect("read public-parity worktree entry"))
            .filter(|entry| {
                entry
                    .file_type()
                    .expect("read public-parity worktree entry type")
                    .is_dir()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            entries.len(),
            1,
            "public-parity workspace must have exactly one worktree"
        );
        entries[0].path().join("pending.json")
    }

    fn pending_bytes(&self) -> Vec<u8> {
        fs::read(self.pending_path()).expect("read public-parity pending state bytes")
    }

    fn tag_first_commit(&self, name: &str) {
        let repository =
            Repository::open(&self.cwd).expect("open public-parity repository for tag");
        let commit = repository
            .find_commit(self.first_commit)
            .expect("find public-parity first commit");
        let object = commit.as_object();
        let signature = fixture_signature();
        repository
            .tag(name, object, &signature, "public-parity baseline", false)
            .expect("create public-parity annotated tag");
    }
}

impl Drop for PublicRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fixture_signature() -> Signature<'static> {
    Signature::new(
        "Soda Contract",
        "soda-contract@example.invalid",
        &Time::new(1_700_000_000, 0),
    )
    .expect("create public-parity fixture signature")
}

fn write_worktree_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create public-parity file parent");
    }
    fs::write(path, content).expect("write public-parity worktree file");
}

fn commit_index(repository: &Repository, message: &str, label: &str) -> Oid {
    let mut index = repository.index().expect("open public-parity commit index");
    index.write().expect("write public-parity commit index");
    let tree_id = index.write_tree().expect("write public-parity commit tree");
    let tree = repository
        .find_tree(tree_id)
        .expect("open public-parity commit tree");
    let signature = fixture_signature();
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
        .unwrap_or_else(|error| panic!("create public-parity {label}: {error}"))
}

fn seed_initial_commit(repository: &Repository) -> Oid {
    let workdir = repository
        .workdir()
        .expect("public-parity repository has a worktree");
    for (path, content) in [
        ("tracked.txt", "base\n"),
        ("old-only.txt", "old\n"),
        ("nested/child.txt", "nested\n"),
    ] {
        write_worktree_file(workdir, path, content);
    }
    let mut index = repository
        .index()
        .expect("open public-parity initial index");
    for path in ["tracked.txt", "old-only.txt", "nested/child.txt"] {
        index
            .add_path(Path::new(path))
            .unwrap_or_else(|error| panic!("stage public-parity {path}: {error}"));
    }
    index.write().expect("write public-parity initial index");
    commit_index(repository, "public-parity base", "initial commit")
}

fn require_ok(result: &RunResult, label: &str) {
    assert_eq!(
        result.status, 0,
        "{label} failed\nstdout:\n{}\nstderr:\n{}",
        result.stdout, result.stderr
    );
}

#[test]
fn merge_ancestry_records_remote_parent_without_changing_the_tree() {
    let repo = PublicRepo::new();
    let incoming = repo.add_remote_branch("origin", "main");
    let repository = Repository::open(&repo.cwd).expect("open ancestry-merge repository");
    let current = repository
        .head()
        .expect("read ancestry-merge HEAD")
        .peel_to_commit()
        .expect("peel ancestry-merge HEAD");
    let current_id = current.id();
    let current_tree = current.tree_id();
    let before = repo.git_snapshot();

    for reason in ["", "   "] {
        let result = repo.run_sd(&["merge", "ancestry", "origin/main", "-d", reason]);
        assert_eq!(result.status, 1, "empty ancestry reason must fail");
        assert!(parse_json(&result, "empty ancestry reason")["error"]
            .as_str()
            .is_some_and(|error| error.contains("requires -d <text>")));
    }

    let status = parse_json(&repo.run_sd(&["status"]), "ancestry status");
    let worktree = status["data"]["summary"]["worktree"]
        .as_str()
        .expect("ancestry status has a worktree");
    let unsubmit_path = repo
        .cwd
        .join(".sd")
        .join("worktrees")
        .join(worktree)
        .join("unsubmit-transaction.json");
    fs::write(&unsubmit_path, "{}").expect("seed active unsubmit transaction");
    let blocked = repo.run_sd(&[
        "merge",
        "ancestry",
        "origin/main",
        "-d",
        "record upstream ancestry",
    ]);
    assert_eq!(
        blocked.status, 1,
        "active unsubmit transaction must block ancestry merge"
    );
    assert_git_snapshot_unchanged(&repo, &before, "blocked ancestry merge");
    fs::remove_file(unsubmit_path).expect("remove seeded unsubmit transaction");

    let preview = repo.run_sd(&["merge", "ancestry", "origin/main", "-n"]);
    require_ok(&preview, "preview ancestry merge");
    let preview_data = parse_json(&preview, "preview ancestry merge")["data"].clone();
    assert_eq!(preview_data["status"], "preview");
    assert_eq!(preview_data["current"], current_id.to_string());
    assert_eq!(preview_data["incoming"], incoming.to_string());
    assert_eq!(preview_data["tree"], current_tree.to_string());
    assert_eq!(
        preview_data["parents"],
        json!([current_id.to_string(), incoming.to_string()])
    );
    assert_git_snapshot_unchanged(&repo, &before, "preview ancestry merge");

    let missing_reason = repo.run_sd(&["merge", "ancestry", "origin/main"]);
    assert_eq!(
        missing_reason.status, 1,
        "ancestry merge must require a reason"
    );
    assert!(
        parse_json(&missing_reason, "missing ancestry reason")["error"]
            .as_str()
            .is_some_and(|error| error.contains("requires -d <text>"))
    );

    let result = repo.run_sd(&[
        "merge",
        "ancestry",
        "origin/main",
        "-d",
        "record upstream ancestry",
    ]);
    require_ok(&result, "execute ancestry merge");
    let data = parse_json(&result, "execute ancestry merge")["data"].clone();
    assert_eq!(data["status"], "completed");
    assert_eq!(data["current"], current_id.to_string());
    assert_eq!(data["incoming"], incoming.to_string());
    assert_eq!(data["tree"], current_tree.to_string());

    let repository = Repository::open(&repo.cwd).expect("reopen ancestry-merge repository");
    let recovery_ref = data["recoveryRef"]
        .as_str()
        .expect("ancestry merge returns a recovery ref");
    assert_eq!(
        repository
            .find_reference(recovery_ref)
            .expect("find ancestry recovery ref")
            .target(),
        Some(current_id)
    );
    let merged = repository
        .head()
        .expect("read merged ancestry HEAD")
        .peel_to_commit()
        .expect("peel merged ancestry HEAD");
    assert_eq!(merged.parent_count(), 2);
    assert_eq!(
        merged.parent_id(0).expect("first ancestry parent"),
        current_id
    );
    assert_eq!(
        merged.parent_id(1).expect("second ancestry parent"),
        incoming
    );
    assert_eq!(merged.tree_id(), current_tree);
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt")).expect("read retained tracked file"),
        b"base\n"
    );
    assert!(!repo.cwd.join("incoming-only.txt").exists());

    let repeated = repo.run_sd(&[
        "merge",
        "ancestry",
        "origin/main",
        "-d",
        "record upstream ancestry",
    ]);
    require_ok(&repeated, "repeat ancestry merge");
    assert_eq!(
        parse_json(&repeated, "repeat ancestry merge")["data"]["status"],
        "already-integrated"
    );
    assert_eq!(
        Repository::open(&repo.cwd)
            .expect("reopen repeated ancestry repository")
            .head()
            .expect("read repeated ancestry HEAD")
            .target(),
        Some(merged.id())
    );
}

fn parse_json(result: &RunResult, label: &str) -> Value {
    serde_json::from_str(&result.stdout).unwrap_or_else(|error| {
        panic!(
            "parse {label} JSON: {error}\nstdout:\n{}\nstderr:\n{}",
            result.stdout, result.stderr
        )
    })
}

fn assert_data_paths(result: &RunResult, expected: &[&str], label: &str) {
    require_ok(result, label);
    let output = parse_json(result, label);
    assert_eq!(
        output["data"],
        json!(expected
            .iter()
            .map(|path| json!({ "path": path }))
            .collect::<Vec<_>>()),
        "{label} path array differs\nstdout:\n{}\nstderr:\n{}",
        result.stdout,
        result.stderr
    );
}

fn assert_git_snapshot_unchanged(repo: &PublicRepo, before: &GitSnapshot, label: &str) {
    let after = repo.git_snapshot();
    assert_eq!(after.head, before.head, "{label} must preserve HEAD");
    assert_eq!(
        after.index, before.index,
        "{label} must preserve index bytes"
    );
    assert_eq!(
        after.worktree, before.worktree,
        "{label} must preserve worktree bytes"
    );
}

#[test]
fn submit_autocrlf_stores_the_git_add_blob() {
    let repo = PublicRepo::new();
    let repository = Repository::open(&repo.cwd).expect("open autocrlf parity repository");
    repository
        .config()
        .expect("open autocrlf parity config")
        .set_str("core.autocrlf", "true")
        .expect("enable autocrlf");
    write_worktree_file(&repo.cwd, "tracked.txt", "hello\r\nworld\r\n");
    let expected = repo.expected_git_add_blob("tracked.txt");

    require_ok(
        &repo.run_sd(&["submit", "-d", "CRLF portability"]),
        "submit CRLF worktree bytes",
    );
    let actual = repository
        .revparse_single("HEAD:tracked.txt")
        .expect("resolve submitted CRLF blob");
    assert_eq!(
        actual.id(),
        expected,
        "submit must store Git's canonical blob"
    );
}

#[test]
fn submit_autocrlf_preserves_binary_git_add_blobs() {
    for bytes in [
        b"binary\0\r\nbytes\r\n".as_slice(),
        b"one\rtwo\r\n".as_slice(),
    ] {
        let repo = PublicRepo::new();
        let repository = Repository::open(&repo.cwd).expect("open binary portability repository");
        repository
            .config()
            .expect("open binary portability config")
            .set_str("core.autocrlf", "true")
            .expect("enable binary portability autocrlf");
        fs::write(repo.cwd.join("tracked.txt"), bytes).expect("write binary portability bytes");
        let expected = repo.expected_git_add_blob("tracked.txt");

        require_ok(
            &repo.run_sd(&["submit", "-d", "binary portability"]),
            "submit binary worktree bytes",
        );
        let actual = repository
            .revparse_single("HEAD:tracked.txt")
            .expect("resolve submitted binary blob");
        assert_eq!(actual.id(), expected, "binary bytes must match Git add");
    }
}

#[test]
fn submit_ignores_commit_signing_config_without_a_key() {
    let repo = PublicRepo::new();
    let repository = Repository::open(&repo.cwd).expect("open signing portability repository");
    let mut config = repository
        .config()
        .expect("open signing portability config");
    config
        .set_bool("commit.gpgsign", true)
        .expect("enable commit signing config");
    config
        .set_str("user.signingkey", "soda-test-no-such-key")
        .expect("configure unavailable signing key");
    write_worktree_file(&repo.cwd, "tracked.txt", "edited\n");
    let expected = repo.expected_git_add_blob("tracked.txt");

    require_ok(
        &repo.run_sd(&["submit", "-d", "signing portability"]),
        "submit with unavailable signing key",
    );
    let actual = repository
        .revparse_single("HEAD:tracked.txt")
        .expect("resolve unsigned submitted blob");
    assert_eq!(actual.id(), expected);
}

#[test]
fn crlf_diff_and_chunks_report_the_same_one_line_edit() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    write_worktree_file(
        &repo.cwd,
        "tracked.txt",
        "1\r\nB\r\n3\r\n4\r\n5\r\n6\r\n7\r\n",
    );
    require_ok(
        &repo.run_sd(&["change", "wip"]),
        "create CRLF diff changelist",
    );
    require_ok(
        &repo.run_sd(&["assign", "-c", "wip", "tracked.txt"]),
        "assign CRLF edit",
    );
    for (args, chunk_stream) in [
        (vec!["diff", "tracked.txt"], false),
        (vec!["chunks", "tracked.txt"], true),
    ] {
        let result = repo.run_sd(&args);
        require_ok(&result, "inspect CRLF chunks");
        let output = parse_json(&result, "CRLF chunks");
        let chunks = output["data"]
            .as_array()
            .expect("CRLF chunk data is an array")
            .iter()
            .filter(|record| {
                record["path"] == "tracked.txt" && (chunk_stream || record["kind"] == "chunk")
            })
            .map(|record| {
                json!({
                    "path": record["path"],
                    "worktreeStart": record["worktreeStart"],
                    "worktreeLines": record["worktreeLines"],
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(
            chunks,
            vec![json!({"path": "tracked.txt", "worktreeStart": 2, "worktreeLines": 1})]
        );
    }
}

#[test]
fn crlf_chunk_submit_cleans_only_the_selected_worktree_edit() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    let worktree = "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n";
    write_worktree_file(&repo.cwd, "tracked.txt", worktree);
    require_ok(
        &repo.run_sd(&["change", "cl-a"]),
        "create CRLF submit changelist",
    );
    require_ok(
        &repo.run_sd(&["chunk", "-c", "cl-a", "tracked.txt:2-2"]),
        "assign CRLF submit chunk",
    );
    require_ok(
        &repo.run_sd(&["submit", "-c", "cl-a", "-d", "selected CRLF edit"]),
        "submit selected CRLF chunk",
    );
    let repository = Repository::open(&repo.cwd).expect("open CRLF chunk submit repository");
    let actual = repository
        .revparse_single("HEAD:tracked.txt")
        .expect("resolve CRLF partial-submit blob");
    assert_eq!(
        actual
            .as_blob()
            .expect("partial-submit object is a blob")
            .content(),
        b"1\nB\n3\n4\n5\n6\n7\n"
    );
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt")).expect("read CRLF worktree"),
        worktree.as_bytes()
    );
}

#[test]
fn crlf_opened_lists_each_changelists_owned_file() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    write_worktree_file(
        &repo.cwd,
        "tracked.txt",
        "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n",
    );
    require_ok(
        &repo.run_sd(&["change", "cl-a"]),
        "create shared-file changelist",
    );
    require_ok(
        &repo.run_sd(&["chunk", "-c", "cl-a", "tracked.txt:2-2"]),
        "assign one shared-file chunk",
    );
    let result = repo.run_sd(&["opened"]);
    require_ok(&result, "inspect shared opened file");
    let output = parse_json(&result, "shared opened file");
    let files = output["data"]["changelists"]
        .as_array()
        .expect("shared opened changelists are an array")
        .iter()
        .map(|record| {
            json!({
                "cl": record["cl"],
                "paths": record["files"].as_array().expect("shared opened files are an array")
                    .iter().map(|file| file["path"].clone()).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        vec![
            json!({"cl": "default", "paths": ["tracked.txt"]}),
            json!({"cl": "cl-a", "paths": ["tracked.txt"]}),
        ]
    );
    let all = repo.run_sd(&["opened", "-a"]);
    require_ok(&all, "inspect all shared opened files");
    assert_eq!(
        parse_json(&all, "all shared opened files")["data"],
        output["data"],
        "opened -a remains a compatibility alias for the all-changelist view"
    );
}

#[test]
fn crlf_chunk_revert_preserves_the_sibling_edit_in_checkout_form() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    write_worktree_file(
        &repo.cwd,
        "tracked.txt",
        "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n",
    );
    require_ok(
        &repo.run_sd(&["change", "cl-a"]),
        "create CRLF revert changelist",
    );
    require_ok(
        &repo.run_sd(&["chunk", "-c", "cl-a", "tracked.txt:2-2"]),
        "assign CRLF revert chunk",
    );
    require_ok(
        &repo.run_sd(&["revert", "-c", "cl-a", "tracked.txt"]),
        "revert selected CRLF chunk",
    );
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt")).expect("read reverted CRLF worktree"),
        b"1\r\n2\r\n3\r\n4\r\n5\r\nF\r\n7\r\n"
    );
}

#[test]
fn unassigned_crlf_chunks_return_to_default_pending_files() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    write_worktree_file(
        &repo.cwd,
        "tracked.txt",
        "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n",
    );
    require_ok(
        &repo.run_sd(&["change", "cl-a"]),
        "create unassign changelist",
    );
    require_ok(
        &repo.run_sd(&["assign", "-c", "cl-a", "tracked.txt"]),
        "open file in named changelist",
    );
    require_ok(
        &repo.run_sd(&["chunk", "-c", "cl-a", "tracked.txt:2-2"]),
        "assign named CRLF chunk",
    );
    require_ok(
        &repo.run_sd(&["chunk", "-d", "tracked.txt:2-2"]),
        "return CRLF chunk to default",
    );
    let opened = repo.run_sd(&["opened"]);
    require_ok(&opened, "inspect default pending files");
    let output = parse_json(&opened, "default pending files");
    let membership = output["data"]["changelists"]
        .as_array()
        .expect("opened changelists are an array")
        .iter()
        .map(|record| {
            json!({
                "cl": record["cl"],
                "paths": record["files"].as_array().expect("opened files are an array")
                    .iter().map(|file| file["path"].clone()).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let chunks = repo.run_sd(&["chunks", "tracked.txt"]);
    require_ok(&chunks, "inspect default CRLF chunks");
    let output = parse_json(&chunks, "default CRLF chunks");
    let ownership = output["data"]
        .as_array()
        .expect("default chunks are an array")
        .iter()
        .map(|record| json!({"worktreeStart": record["worktreeStart"], "cl": record["cl"]}))
        .collect::<Vec<_>>();
    let pending: Value =
        serde_json::from_slice(&repo.pending_bytes()).expect("decode unassigned pending state");
    let pending_changelists = pending["changelists"]
        .as_object()
        .expect("pending changelists are an object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        (pending_changelists, membership, ownership),
        (
            vec!["default"],
            vec![json!({"cl": "default", "paths": ["tracked.txt"]})],
            vec![
                json!({"worktreeStart": 2, "cl": "default"}),
                json!({"worktreeStart": 6, "cl": "default"}),
            ]
        )
    );
}

#[test]
fn crlf_full_chunk_submit_closes_the_consumed_sibling_file() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    write_worktree_file(
        &repo.cwd,
        "tracked.txt",
        "A\r\nB\r\nC\r\nD\r\nE\r\nF\r\nG\r\n",
    );
    require_ok(
        &repo.run_sd(&["change", "cl-a"]),
        "create full-chunk changelist",
    );
    require_ok(
        &repo.run_sd(&["chunk", "-c", "cl-a", "tracked.txt:1-7"]),
        "assign complete CRLF edit",
    );
    require_ok(
        &repo.run_sd(&["submit", "-c", "cl-a"]),
        "submit complete CRLF edit",
    );
    let repository = Repository::open(&repo.cwd).expect("open complete CRLF submit repository");
    let blob = repository
        .revparse_single("HEAD:tracked.txt")
        .expect("resolve complete CRLF submit blob");
    let pending: Value = serde_json::from_slice(&repo.pending_bytes())
        .expect("decode complete-submit pending state");
    assert_eq!(
        (
            blob.as_blob()
                .expect("submitted object is a blob")
                .content(),
            &pending["changelists"]["default"]["files"]
        ),
        (b"A\nB\nC\nD\nE\nF\nG\n".as_slice(), &json!([]))
    );
}

#[test]
fn unassigning_one_crlf_chunk_keeps_the_other_named_chunk_submittable() {
    let repo = PublicRepo::new();
    repo.seed_crlf_lines();
    write_worktree_file(
        &repo.cwd,
        "tracked.txt",
        "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n",
    );
    require_ok(
        &repo.run_sd(&["change", "cl-a"]),
        "create multi-chunk changelist",
    );
    for spec in ["tracked.txt:2-2", "tracked.txt:6-6"] {
        require_ok(
            &repo.run_sd(&["chunk", "-c", "cl-a", spec]),
            "assign named CRLF chunk",
        );
    }
    require_ok(
        &repo.run_sd(&["chunk", "-d", "tracked.txt:2-2"]),
        "return one chunk to default",
    );
    require_ok(
        &repo.run_sd(&["submit", "-c", "cl-a"]),
        "submit remaining named chunk",
    );
    let repository = Repository::open(&repo.cwd).expect("open remaining-chunk repository");
    let blob = repository
        .revparse_single("HEAD:tracked.txt")
        .expect("resolve remaining-chunk submit blob");
    assert_eq!(
        blob.as_blob()
            .expect("remaining-chunk object is a blob")
            .content(),
        b"1\n2\n3\n4\n5\nF\n7\n"
    );
}

#[test]
fn status_summary_matches_full_snapshot() {
    let repo = PublicRepo::new();
    let have_rev = {
        let repository = Repository::open(&repo.cwd).expect("open pending fixture repository");
        let object = repository
            .revparse_single("HEAD:tracked.txt")
            .expect("resolve pending fixture blob");
        object
            .as_blob()
            .expect("pending haveRev must refer to a blob")
            .id()
            .to_string()
    };
    let pending = json!({
        "version": 2,
        "changelists": {
            "default": {
                "description": "pending status fixture",
                "createdAt": "2026-10-06T00:00:00.000Z",
                "updatedAt": "2026-10-06T00:00:00.000Z",
                "files": [{
                    "workspacePath": repo.cwd.join("tracked.txt").to_string_lossy(),
                    "depotPath": "//depot/tracked.txt",
                    "action": "edit",
                    "type": "text",
                    "haveRev": have_rev,
                    "openedAt": "2026-10-06T00:00:00.000Z"
                }]
            }
        }
    });
    serde_json::from_value::<soda_rs::sidecar::PendingState>(pending.clone())
        .expect("pending fixture must match the native schema");
    fs::write(
        repo.pending_path(),
        serde_json::to_vec(&pending).expect("serialize public-parity pending fixture"),
    )
    .expect("seed primary pending state");
    let pending_before = repo.pending_bytes();
    let tracked_before =
        fs::read(repo.cwd.join("tracked.txt")).expect("read public-parity tracked bytes before");

    let full_result = repo.run_sd(&["status"]);
    require_ok(&full_result, "full status");
    let full = parse_json(&full_result, "full status");

    let summary_result = repo.run_sd(&["status", "-s"]);
    assert_eq!(
        summary_result.status, 0,
        "status -s must succeed\nstdout:\n{}\nstderr:\n{}",
        summary_result.stdout, summary_result.stderr
    );
    let summary = parse_json(&summary_result, "status -s");
    assert_eq!(summary["ok"], true, "status -s must return ok:true");
    assert_eq!(
        summary["schemaVersion"], full["schemaVersion"],
        "status -s must preserve schemaVersion"
    );
    let data = summary["data"]
        .as_object()
        .expect("status -s data must be an object");
    assert_eq!(
        data.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["summary"],
        "status -s data keyset must contain only summary"
    );
    assert_eq!(
        summary["data"]["summary"], full["data"]["summary"],
        "status -s summary must equal full status summary"
    );
    for token in ["snapshotToken", "sodaStateToken"] {
        assert!(
            full["data"]["summary"][token]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "full status must contain a nonempty {token}"
        );
        assert_eq!(
            summary["data"]["summary"][token], full["data"]["summary"][token],
            "status -s {token} token must match full status"
        );
    }
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt"))
            .expect("read public-parity tracked bytes after status"),
        tracked_before,
        "status calls must preserve literal tracked bytes"
    );
    assert_eq!(
        repo.pending_bytes(),
        pending_before,
        "full and summary status must preserve primary pending.json bytes"
    );
}

#[test]
fn print_reads_historical_content() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["print", "tracked.txt@HEAD~1"]);
    require_ok(&result, "historical tracked print");
    let output = parse_json(&result, "historical tracked print");
    assert_eq!(
        output["data"],
        json!([{"path": "tracked.txt", "content": "base\n"}]),
        "historical tracked print content differs\nstdout:\n{}\nstderr:\n{}",
        result.stdout,
        result.stderr
    );
    assert_git_snapshot_unchanged(&repo, &before, "historical tracked print");
}

#[test]
fn print_reads_deleted_historical_path() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["print", "old-only.txt@HEAD~1"]);
    require_ok(&result, "historical deleted-path print");
    let output = parse_json(&result, "historical deleted-path print");
    assert_eq!(
        output["data"],
        json!([{"path": "old-only.txt", "content": "old\n"}]),
        "historical deleted-path print content differs\nstdout:\n{}\nstderr:\n{}",
        result.stdout,
        result.stderr
    );
    assert_git_snapshot_unchanged(&repo, &before, "historical deleted-path print");
}

#[test]
fn tagged_revision_uses_native_commit() {
    let repo = PublicRepo::new();
    repo.tag_first_commit("baseline");
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["print", "tracked.txt@baseline"]);
    require_ok(&result, "annotated-tag historical print");
    let output = parse_json(&result, "annotated-tag historical print");
    assert_eq!(
        output["data"],
        json!([{"path": "tracked.txt", "content": "base\n"}]),
        "annotated-tag print must read its native commit\nstdout:\n{}\nstderr:\n{}",
        result.stdout,
        result.stderr
    );
    assert_git_snapshot_unchanged(&repo, &before, "annotated-tag historical print");
}

#[test]
fn invalid_revision_returns_native_error_without_mutating_git() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["print", "tracked.txt@requested-missing-revision"]);
    assert_eq!(
        result.status, 1,
        "invalid revision must fail\nstdout:\n{}\nstderr:\n{}",
        result.stdout, result.stderr
    );
    let output = parse_json(&result, "invalid-revision print");
    assert_eq!(output["ok"], false, "invalid revision must return ok:false");
    assert!(
        output["error"]
            .as_str()
            .is_some_and(|error| error.contains("cannot resolve revision @requested-missing-revision")),
        "invalid revision error must identify revision resolution failure\nstdout:\n{}\nstderr:\n{}",
        result.stdout,
        result.stderr
    );
    assert_git_snapshot_unchanged(&repo, &before, "invalid-revision print");
    assert_eq!(
        fs::read(repo.cwd.join("tracked.txt")).expect("read public-parity current tracked bytes"),
        b"current\n",
        "invalid revision must preserve current tracked bytes"
    );
}

#[test]
fn files_uses_one_historical_revision_for_the_whole_query() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let result = repo.run_sd(&["files", "old-only.txt@HEAD~1", "tracked.txt"]);
    assert_data_paths(
        &result,
        &["old-only.txt", "tracked.txt"],
        "files with one historical revision",
    );
}

#[test]
fn files_rejects_conflicting_revisions() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["files", "*@HEAD~1", "*@HEAD"]);
    assert_eq!(
        result.status, 1,
        "conflicting files revisions must fail\nstdout:\n{}\nstderr:\n{}",
        result.stdout, result.stderr
    );
    let output = parse_json(&result, "conflicting files revisions");
    assert_eq!(
        output["ok"], false,
        "conflicting files revisions must return ok:false"
    );
    assert!(
        output["error"]
            .as_str()
            .is_some_and(|error| error.contains("one revision per files query")),
        "conflicting revisions error must explain one revision per files query\nstdout:\n{}\nstderr:\n{}",
        result.stdout,
        result.stderr
    );
    assert_git_snapshot_unchanged(&repo, &before, "conflicting files revisions");
}

#[test]
fn files_dot_lists_tracked_paths_under_invocation_directory() {
    let repo = PublicRepo::new();
    assert_data_paths(
        &repo.run_sd(&["files", "."]),
        &["nested/child.txt", "old-only.txt", "tracked.txt"],
        "files dot from repository root",
    );
    assert_data_paths(
        &repo.run_sd_from(&repo.cwd.join("nested"), &["files", "."]),
        &["nested/child.txt"],
        "files dot from nested directory",
    );
}

#[test]
fn files_star_keeps_slash_boundary() {
    let repo = PublicRepo::new();
    assert_data_paths(
        &repo.run_sd(&["files", "*.txt"]),
        &["old-only.txt", "tracked.txt"],
        "files star",
    );
    assert_data_paths(
        &repo.run_sd(&["files", "nested/..."]),
        &["nested/child.txt"],
        "files nested recursive pattern",
    );
}

#[test]
fn files_strips_legacy_depot_prefix() {
    let repo = PublicRepo::new();
    assert_data_paths(
        &repo.run_sd(&["files", "//depot/nested/..."]),
        &["nested/child.txt"],
        "files legacy depot prefix",
    );
}

#[test]
fn print_accepts_multiple_independent_revision_selectors() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["print", "tracked.txt@HEAD~1", "new-only.txt"]);
    require_ok(&result, "multi-file print");
    assert_eq!(
        parse_json(&result, "multi-file print")["data"],
        json!([
            {"path": "tracked.txt", "content": "base\n"},
            {"path": "new-only.txt", "content": "new\n"}
        ])
    );
    assert_git_snapshot_unchanged(&repo, &before, "multi-file print");
}

#[test]
fn print_quiet_glob_reads_matching_committed_files() {
    let repo = PublicRepo::new();
    let result = repo.run_sd(&["print", "-q", "*.txt"]);
    require_ok(&result, "quiet glob print");
    assert_eq!(
        parse_json(&result, "quiet glob print")["data"],
        json!([
            {"path": "old-only.txt", "content": "old\n"},
            {"path": "tracked.txt", "content": "base\n"}
        ])
    );
}

#[test]
fn print_missing_file_is_an_error_record_alongside_valid_content() {
    let repo = PublicRepo::new();
    repo.seed_second_commit();
    let result = repo.run_sd(&["print", "old-only.txt@HEAD", "tracked.txt"]);
    require_ok(&result, "print with missing file");
    assert_eq!(
        parse_json(&result, "print with missing file")["data"],
        json!([
            {"error": "//depot/old-only.txt@HEAD - no such file in depot"},
            {"path": "tracked.txt", "content": "current\n"}
        ])
    );
}

#[test]
fn tracked_literals_and_directories_resolve_from_invocation_directory() {
    let repo = PublicRepo::new();
    assert_data_paths(
        &repo.run_sd(&["files", "nested"]),
        &["nested/child.txt"],
        "files bare directory",
    );
    let nested = repo.cwd.join("nested");
    assert_data_paths(
        &repo.run_sd_from(&nested, &["files", "child.txt", "../tracked.txt"]),
        &["nested/child.txt", "tracked.txt"],
        "files invocation-relative literals",
    );
    let result = repo.run_sd_from(&nested, &["print", "child.txt", "../tracked.txt"]);
    require_ok(&result, "print invocation-relative literals");
    assert_eq!(
        parse_json(&result, "print invocation-relative literals")["data"],
        json!([
            {"path": "nested/child.txt", "content": "nested\n"},
            {"path": "tracked.txt", "content": "base\n"}
        ])
    );
}

#[test]
fn files_invalid_revision_is_reported_before_selecting_paths() {
    let repo = PublicRepo::new();
    let before = repo.git_snapshot();
    let result = repo.run_sd(&["files", "tracked.txt@requested-missing-revision"]);
    assert_eq!(result.status, 1, "invalid files revision must fail");
    let output = parse_json(&result, "invalid files revision");
    assert_eq!(output["ok"], false);
    assert!(output["error"].as_str().is_some_and(|error| {
        error.contains("cannot resolve revision @requested-missing-revision")
    }));
    assert_git_snapshot_unchanged(&repo, &before, "invalid files revision");
}

#[test]
fn empty_revision_suffix_uses_head_and_empty_path_selects_root_files() {
    let repo = PublicRepo::new();
    assert_data_paths(
        &repo.run_sd(&["files", "@HEAD"]),
        &["old-only.txt", "tracked.txt"],
        "empty files selector",
    );
    let result = repo.run_sd(&["print", "tracked.txt@"]);
    require_ok(&result, "empty print revision suffix");
    assert_eq!(
        parse_json(&result, "empty print revision suffix")["data"],
        json!([{"path": "tracked.txt", "content": "base\n"}])
    );
}
