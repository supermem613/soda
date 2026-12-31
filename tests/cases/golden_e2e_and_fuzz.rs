use crate::support::oracle::Prng;
use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, ZipWriter};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const OUTSIDE_CONTENT: &str = "golden-private-outside-payload-7f6d29b4";

struct GoldenFixture {
    base: PathBuf,
    root: PathBuf,
    home: PathBuf,
    outside: PathBuf,
}

impl GoldenFixture {
    fn new(name: &str) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("soda-{name}-{}", Uuid::new_v4()));
        let root = base.join("work").join("repo");
        let home = base.join("home");
        let outside = base.join("outside");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), "")?;
        fs::write(&outside, format!("{OUTSIDE_CONTENT}\n"))?;
        fs::write(root.join("tracked.txt"), "line 1\nline 2\nline 3\n")?;
        fs::write(root.join("seed.txt"), "seed alpha\n")?;
        fs::write(root.join("conflict.txt"), "base conflict\n")?;

        let repository =
            Repository::init_opts(&root, RepositoryInitOptions::new().initial_head("main"))?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Soda golden fixture")?;
            config.set_str("user.email", "golden@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }
        let mut index = repository.index()?;
        index.add_all(
            ["tracked.txt", "seed.txt", "conflict.txt"],
            IndexAddOption::DEFAULT,
            None,
        )?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::new(
            "Soda golden fixture",
            "golden@example.invalid",
            &Time::new(1_700_000_000, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Golden initial commit",
            &tree,
            &[],
        )?;
        fs::write(root.join("seed.txt"), "seed beta\n")?;
        let mut index = repository.index()?;
        index.add_all(["seed.txt"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let parent = repository.head()?.peel_to_commit()?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Golden seed commit",
            &tree,
            &[&parent],
        )?;

        Ok(Self {
            base,
            root,
            home,
            outside,
        })
    }

    fn sd(&self, args: &[&str]) -> (i32, String, String) {
        crate::support::native_cli::run_in_process_cli(&self.root, &self.home, args)
    }

    fn sd_success(&self, args: &[&str]) -> TestResult<Value> {
        let (code, stdout, stderr) = self.sd(args);
        assert_eq!(
            code, 0,
            "sd {:?} failed:\nstdout: {stdout}\nstderr: {stderr}",
            args
        );
        if stdout.trim().starts_with('{') {
            let response: Value = serde_json::from_str(&stdout)
                .map_err(|error| format!("sd {:?} invalid JSON: {error}\n{stdout}", args))?;
            if response["ok"].is_boolean() {
                assert_eq!(response["ok"], true, "sd {:?}: {response}", args);
                Ok(response["data"].clone())
            } else {
                Ok(response)
            }
        } else {
            Ok(json!({}))
        }
    }

    fn commit_current(&self, message: &str) -> TestResult<Oid> {
        commit_worktree(&Repository::open(&self.root)?, &self.root, message)
    }

    fn protected(&self) -> TestResult<ProtectedSnapshot> {
        let mut git = BTreeMap::new();
        let mut sd = BTreeMap::new();
        let mut worktree = BTreeMap::new();
        collect_files(
            &self.root.join(".git"),
            &self.root.join(".git"),
            &mut git,
            &[],
        )?;
        // WHY: Rejected CLI invocations still append to the audit log; undo and redo are protected state.
        collect_files(
            &self.root.join(".sd"),
            &self.root.join(".sd"),
            &mut sd,
            &["journal"],
        )?;
        collect_files(&self.root, &self.root, &mut worktree, &[".git", ".sd"])?;
        if let Some(bytes) = sd.get_mut(Path::new("meta.json")) {
            normalize_last_used(bytes);
        }
        let outside = match fs::read(&self.outside) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(ProtectedSnapshot {
            git,
            sd,
            worktree,
            outside,
        })
    }
}

impl Drop for GoldenFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ProtectedSnapshot {
    git: FileSnapshot,
    sd: FileSnapshot,
    worktree: FileSnapshot,
    outside: Option<Vec<u8>>,
}

#[derive(Debug, PartialEq, Eq)]
enum FileEntry {
    File(Vec<u8>),
    Symlink(PathBuf),
}

type FileSnapshot = BTreeMap<PathBuf, FileEntry>;

fn collect_files(
    root: &Path,
    directory: &Path,
    output: &mut FileSnapshot,
    excluded_roots: &[&str],
) -> TestResult {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if directory == root && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root)?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if !excluded_roots
                .iter()
                .any(|name| relative == Path::new(name))
            {
                collect_files(root, &path, output, excluded_roots)?;
            }
        } else if file_type.is_file() {
            output.insert(relative.to_path_buf(), FileEntry::File(fs::read(&path)?));
        } else if file_type.is_symlink() {
            output.insert(
                relative.to_path_buf(),
                FileEntry::Symlink(fs::read_link(&path)?),
            );
        }
    }
    Ok(())
}

fn normalize_last_used(entry: &mut FileEntry) {
    let FileEntry::File(bytes) = entry else {
        return;
    };
    let Ok(fields) = serde_json::from_slice::<BTreeMap<String, &RawValue>>(bytes) else {
        return;
    };
    let Some(timestamp) = fields.get("lastUsed").map(|value| value.get()) else {
        return;
    };
    // WHY: RawValue borrows the exact JSON span, so normalizing the timestamp leaves all other bytes intact.
    let start = timestamp.as_ptr() as usize - bytes.as_ptr() as usize;
    bytes.splice(
        start..start + timestamp.len(),
        b"\"<lastUsed>\"".iter().copied(),
    );
}

fn commit_worktree(repository: &Repository, root: &Path, message: &str) -> TestResult<Oid> {
    let mut index = repository.index()?;
    index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree = repository.find_tree(index.write_tree()?)?;
    let signature = Signature::new(
        "Soda golden fixture",
        "golden@example.invalid",
        &Time::new(1_700_000_100, 0),
    )?;
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok());
    let parents = parent.iter().collect::<Vec<_>>();
    let oid = repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )?;
    let _ = root;
    Ok(oid)
}

fn hostile_pool(seed: u64, absolute_escape: &Path) -> Vec<String> {
    let mut prng = Prng::new(seed);
    let mut pool = vec![
        "--long-flag".to_owned(),
        "-ab".to_owned(),
        "-g".to_owned(),
        "invalid=val".to_owned(),
        "../../outside".to_owned(),
        "..\\..\\outside".to_owned(),
        absolute_escape.to_string_lossy().into_owned(),
        "; echo fuzz".to_owned(),
        "$(echo fuzz)".to_owned(),
        "`echo fuzz`".to_owned(),
        "| echo fuzz".to_owned(),
        "' OR 1=1 --".to_owned(),
        String::new(),
        "bad\u{0}name".to_owned(),
        "x".repeat(4096),
        "refs/heads/../../outside".to_owned(),
        "stream name;$(echo fuzz)".to_owned(),
        "{malformed".to_owned(),
        "[1,2".to_owned(),
        "{\"ok\":".to_owned(),
    ];
    let prefixes = ["", "refs/heads/", "stream-", "pending-", "label-"];
    let traversals = ["", "../", "../../", "..\\", "..\\..\\"];
    let metacharacters = ["; ", " | ", "$()", "`", "'", "&&", "<", ">"];
    let controls = ["", "\0", "\t", "\n", "\r", "\u{1b}"];
    for _ in 0..48 {
        let prefix = prefixes[prng.gen_range(prefixes.len() as u64) as usize];
        let traversal = traversals[prng.gen_range(traversals.len() as u64) as usize];
        let meta = metacharacters[prng.gen_range(metacharacters.len() as u64) as usize];
        let control = controls[prng.gen_range(controls.len() as u64) as usize];
        let width = [0, 8, 64, 256, 4096][prng.gen_range(5) as usize];
        let nonce = prng.next_u64();
        pool.push(format!(
            "{prefix}{traversal}missing-{nonce:016x}{meta}{control}{}",
            "x".repeat(width)
        ));
    }
    pool
}

enum BoundaryResponse<'a> {
    Reject,
    Diagnostic(&'a str),
    EmptyList,
    PrintErrors,
    EmptySchema,
}

struct BoundaryOracle<'a> {
    fixture: &'a GoldenFixture,
    before: ProtectedSnapshot,
    failures: Vec<String>,
}

impl<'a> BoundaryOracle<'a> {
    fn new(fixture: &'a GoldenFixture) -> TestResult<Self> {
        Ok(Self {
            fixture,
            before: fixture.protected()?,
            failures: Vec::new(),
        })
    }

    fn reject(&mut self, args: &[&str]) -> TestResult {
        self.check(args, BoundaryResponse::Reject)
    }

    fn check(&mut self, args: &[&str], expected: BoundaryResponse<'_>) -> TestResult {
        let (code, stdout, stderr) = self.fixture.sd(args);
        let after = self.fixture.protected()?;
        for (root, before, after) in [
            (".git", &self.before.git, &after.git),
            (".sd", &self.before.sd, &after.sd),
            ("worktree", &self.before.worktree, &after.worktree),
        ] {
            if before != after {
                let changed = before
                    .keys()
                    .chain(after.keys())
                    .find(|path| before.get(*path) != after.get(*path));
                return Err(format!(
                    "hostile sd {args:?} mutated {root}: {changed:?}\n{stdout}\n{stderr}"
                )
                .into());
            }
        }
        assert_eq!(
            self.before.outside, after.outside,
            "hostile sd {args:?} changed outside file"
        );
        for output in [&stdout, &stderr] {
            assert!(
                !output.contains(OUTSIDE_CONTENT),
                "hostile sd {args:?} leaked outside content"
            );
            assert!(
                !output.to_ascii_lowercase().contains("panicked"),
                "hostile sd {args:?} panicked: {output}"
            );
        }
        let matched = match (code, expected) {
            (_, BoundaryResponse::Diagnostic(message)) => {
                code != 0 && (stdout.contains(message) || stderr.contains(message))
            }
            (0, BoundaryResponse::Reject) => false,
            (0, expected) => {
                serde_json::from_str::<Value>(&stdout).is_ok_and(|response| match expected {
                    BoundaryResponse::EmptySchema => {
                        response["commands"].as_array().is_some_and(Vec::is_empty)
                    }
                    BoundaryResponse::EmptyList => {
                        response["ok"] == true
                            && response["data"].as_array().is_some_and(Vec::is_empty)
                    }
                    BoundaryResponse::PrintErrors => {
                        response["ok"] == true
                            && response["data"].as_array().is_some_and(|items| {
                                !items.is_empty()
                                    && items.iter().all(|item| {
                                        item.as_object().is_some_and(|record| record.len() == 1)
                                            && item["error"].as_str().is_some_and(|error| {
                                                error.ends_with(" - no such file in depot")
                                            })
                                    })
                            })
                    }
                    BoundaryResponse::Reject | BoundaryResponse::Diagnostic(_) => false,
                })
            }
            _ => true,
        };
        if !matched {
            let args = args.iter().map(|arg| preview(arg)).collect::<Vec<_>>();
            self.failures.push(format!(
                "sd {args:?} returned {code}: stdout={:?}, stderr={:?}",
                preview(&stdout),
                preview(&stderr)
            ));
        }
        Ok(())
    }

    fn finish(self) {
        assert!(
            self.failures.is_empty(),
            "{} unexpected boundary responses (first five):\n{}",
            self.failures.len(),
            self.failures
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

fn preview(text: &str) -> &str {
    &text[..text.floor_char_boundary(320)]
}

fn bare_remote(root: &Path, bare: &Path) -> TestResult {
    let root_text = root.to_string_lossy();
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(root_text.as_ref(), bare)?;
    Ok(())
}

fn set_origin(root: &Path, bare: &Path) -> TestResult {
    let repository = Repository::open(root)?;
    match repository.find_remote("origin") {
        Ok(_) => {}
        Err(_) => {
            repository.remote("origin", bare.to_string_lossy().as_ref())?;
        }
    }
    Ok(())
}

fn commit_sibling(
    repository: &Repository,
    message: &str,
    file: &str,
    bytes: &[u8],
) -> TestResult<Oid> {
    let root = repository
        .workdir()
        .ok_or("sibling worktree has no workdir")?;
    fs::write(root.join(file), bytes)?;
    commit_worktree(repository, root, message)
}

#[test]
fn p1_e2e_workspace_lifecycle() -> TestResult {
    let fixture = GoldenFixture::new("p1-e2e")?;
    fixture.sd_success(&["init"])?;
    let status = fixture.sd_success(&["status"])?;
    assert_eq!(status["summary"]["clean"], true);
    let opened = fixture.sd_success(&["opened"])?;
    assert!(opened["changelists"].is_array());
    fixture.sd_success(&["doctor"])?;
    fixture.sd_success(&["uninit"])?;
    assert!(!fixture.root.join(".sd").exists());
    fixture.sd_success(&["init"])?;
    let after = fixture.sd_success(&["status"])?;
    assert_eq!(after["summary"]["stream"], "default");
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt"))?,
        b"line 1\nline 2\nline 3\n"
    );
    Ok(())
}

#[test]
fn p2_e2e_changelist_workflow() -> TestResult {
    let fixture = GoldenFixture::new("p2-e2e")?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["change", "golden-feature"])?;
    fs::write(
        fixture.root.join("tracked.txt"),
        "line 1 feat\nline 2\nline 3\n",
    )?;
    fixture.sd_success(&["assign", "-c", "golden-feature", "tracked.txt"])?;
    fixture.sd_success(&[
        "reword",
        "-c",
        "golden-feature",
        "-d",
        "Seeded golden change",
    ])?;
    let moved = fixture.sd_success(&["move", "tracked.txt", "src/tracked.txt"])?;
    assert_eq!(moved["moves"][0]["from"], "tracked.txt");
    assert_eq!(moved["moves"][0]["to"], "src/tracked.txt");
    let status = fixture.sd_success(&["status"])?;
    assert_ne!(status["summary"]["clean"], true);
    fixture.sd_success(&[
        "submit",
        "-c",
        "golden-feature",
        "-d",
        "Seeded golden submission",
    ])?;
    let final_status = fixture.sd_success(&["status"])?;
    assert_eq!(final_status["summary"]["clean"], true);
    assert!(!fixture.root.join("tracked.txt").exists());
    assert_eq!(
        fs::read(fixture.root.join("src/tracked.txt"))?,
        b"line 1 feat\nline 2\nline 3\n"
    );
    Ok(())
}

#[test]
fn p3_e2e_inspection_readonly() -> TestResult {
    let fixture = GoldenFixture::new("p3-e2e")?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["change", "inspect-feature"])?;
    fs::write(
        fixture.root.join("tracked.txt"),
        "line 1 inspect\nline 2\nline 3\n",
    )?;
    fixture.sd_success(&["assign", "-c", "inspect-feature", "tracked.txt"])?;
    fixture.sd_success(&["chunk", "-c", "inspect-feature", "tracked.txt:1-1"])?;
    let diff = fixture.sd_success(&["diff", "-c", "inspect-feature"])?;
    assert!(diff.is_array());
    let stat = fixture.sd_success(&["diff", "-c", "inspect-feature", "-v", "stat"])?;
    assert!(stat.is_array());
    let stat_files: Vec<_> = stat
        .as_array()
        .expect("stat diff must return an array")
        .iter()
        .filter(|record| record["kind"] == "file")
        .collect();
    assert!(!stat_files.is_empty());
    for file in stat_files {
        assert!(file.get("oldContent").is_none());
        assert!(file.get("newContent").is_none());
        assert!(file.get("diff").is_none());
        assert!(file.get("format").is_none());
    }
    let patch = fixture.sd_success(&["diff", "-c", "inspect-feature", "-v", "patch"])?;
    assert!(patch.is_array());
    let patch_files: Vec<_> = patch
        .as_array()
        .expect("patch diff must return an array")
        .iter()
        .filter(|record| record["kind"] == "file")
        .collect();
    assert!(!patch_files.is_empty());
    for file in patch_files {
        assert!(file.get("oldContent").is_none());
        assert!(file.get("newContent").is_none());
        assert!(file.get("diff").is_some());
        assert!(file.get("format").is_some());
    }
    let chunks = fixture.sd_success(&["chunks", "tracked.txt"])?;
    assert!(chunks.is_array());
    let describe = fixture.sd_success(&["describe", "HEAD"])?;
    assert!(describe.is_array());
    let history = fixture.sd_success(&["history"])?;
    assert!(history.is_object());
    fixture.sd_success(&["files", "tracked.txt"])?;
    let printed = fixture.sd_success(&["print", "tracked.txt"])?;
    assert!(printed.is_array());
    let status = fixture.sd_success(&["status"])?;
    assert_ne!(status["summary"]["clean"], true);
    Ok(())
}

#[test]
fn p4_e2e_conflict_merge_resolution() -> TestResult {
    let fixture = GoldenFixture::new("p4-e2e")?;
    let bare = fixture.base.join("origin.git");
    bare_remote(&fixture.root, &bare)?;
    set_origin(&fixture.root, &bare)?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["stream", "bind", "origin/main"])?;
    fs::write(fixture.root.join("conflict.txt"), "mine conflict\n")?;
    fixture.sd_success(&["assign", "-c", "default", "conflict.txt"])?;
    fixture.commit_current("mine conflict commit")?;

    let sibling = fixture.base.join("sibling");
    git2::build::RepoBuilder::new().clone(bare.to_string_lossy().as_ref(), &sibling)?;
    let sibling_repository = Repository::open(&sibling)?;
    commit_sibling(
        &sibling_repository,
        "incoming conflict",
        "conflict.txt",
        b"other conflict\n",
    )?;
    let mut remote = sibling_repository.find_remote("origin")?;
    remote.push(&["refs/heads/main:refs/heads/main"], None)?;

    fixture.sd_success(&["pull", "-M", "merge"])?;
    let conflicts = fixture.sd_success(&["conflicts"])?;
    assert!(
        conflicts.to_string().contains("conflict.txt"),
        "expected conflict path in {conflicts}"
    );
    fs::write(fixture.root.join("conflict.txt"), "resolved conflict\n")?;
    fixture.sd_success(&["resolve", "conflict.txt"])?;
    let continued = fixture.sd_success(&["continue"])?;
    assert!(continued.is_array());
    let repository = Repository::open(&fixture.root)?;
    let head = repository.head()?.peel_to_commit()?;
    assert!(head.parent_count() >= 1);
    Ok(())
}

#[test]
fn p5_e2e_streams_remote_sync() -> TestResult {
    let fixture = GoldenFixture::new("p5-e2e")?;
    let bare = fixture.base.join("origin.git");
    bare_remote(&fixture.root, &bare)?;
    set_origin(&fixture.root, &bare)?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["stream", "create", "golden-stream"])?;
    fixture.sd_success(&["stream", "bind", "origin/main"])?;
    fs::write(fixture.root.join("remote.txt"), "remote sync payload\n")?;
    fixture.sd_success(&["submit", "-d", "Golden remote sync commit"])?;
    let pushed_oid = Repository::open(&fixture.root)?
        .head()?
        .peel_to_commit()?
        .id();
    fixture.sd_success(&["push"])?;
    let bare_repository = Repository::open_bare(&bare)?;
    assert_eq!(
        bare_repository.refname_to_id("refs/heads/main")?,
        pushed_oid
    );
    Ok(())
}

#[test]
fn p6_e2e_packs_shelves_labels() -> TestResult {
    let fixture = GoldenFixture::new("p6-e2e")?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["change", "shelf-feature"])?;
    fs::write(
        fixture.root.join("tracked.txt"),
        "shelf payload\nline 2\nline 3\n",
    )?;
    fixture.sd_success(&["assign", "-c", "shelf-feature", "tracked.txt"])?;
    let package = fixture.base.join("golden.dpk");
    let package_text = package.to_string_lossy();
    fixture.sd_success(&["pack", "shelf-feature", "-o", package_text.as_ref()])?;
    assert!(package.exists());
    fixture.sd_success(&["shelf", "save", "shelf-feature"])?;
    let shelves = fixture.sd_success(&["shelf", "list"])?;
    assert!(shelves.is_array());
    fixture.sd_success(&["label", "golden-seed"])?;
    let labels = fixture.sd_success(&["labels", "golden-*"])?;
    assert!(labels.is_array());
    fixture.sd_success(&["shelf", "show"])?;
    fixture.sd_success(&["shelf", "restore"])?;
    let final_shelves = fixture.sd_success(&["shelf", "list"])?;
    assert!(final_shelves.is_array());
    Ok(())
}

#[test]
fn p7_e2e_journal_hooks_recovery_report() -> TestResult {
    let fixture = GoldenFixture::new("p7-e2e")?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["hooks", "status"])?;
    fixture.sd_success(&["journal"])?;
    fixture.sd_success(&["recovery", "scan"])?;
    fixture.sd_success(&["report", "create"])?;
    assert!(fixture.root.join(".sd").exists());
    assert!(fixture.root.join(".git").join("hooks").exists());
    Ok(())
}

#[test]
fn p8_e2e_schema_help_config_dev() -> TestResult {
    let fixture = GoldenFixture::new("p8-e2e")?;
    fixture.sd_success(&["init"])?;
    let schema = fixture.sd_success(&["schema"])?;
    assert!(schema.is_object());
    fixture.sd_success(&["help"])?;
    fixture.sd_success(&["config", "set", "user.name", "Golden User"])?;
    let configured = fixture.sd_success(&["config", "get", "user.name"])?;
    assert_eq!(configured[0]["key"], "user.name");
    assert_eq!(configured[0]["value"], "Golden User");
    let persisted: Value =
        serde_json::from_slice(&fs::read(fixture.root.join(".sd/config.json"))?)?;
    assert_eq!(persisted["user"]["name"], "Golden User");
    fixture.sd_success(&["dev", "git-interlock", "status"])?;
    fixture.sd_success(&["sidequest", "status"])?;
    Ok(())
}

#[test]
fn p1_fuzz_lifecycle_inputs() -> TestResult {
    let fixture = GoldenFixture::new("p1-fuzz")?;
    fixture.sd_success(&["init"])?;
    let mut oracle = BoundaryOracle::new(&fixture)?;
    let outside = fixture.outside.to_string_lossy();
    for path in ["", "../../outside", outside.as_ref(), "bad\0path"] {
        oracle.reject(&["init", path])?;
    }
    oracle.reject(&["uninit", "--", "../../outside"])?;
    let pool = hostile_pool(0x5031_0001, &fixture.outside);
    for value in &pool {
        oracle.reject(&["status", value])?;
        oracle.reject(&["connect", value])?;
        oracle.reject(&["clone", value, "bad-clone"])?;
    }
    for value in ["-X", "--long-flag", "-ab", "", "../../outside"] {
        oracle.reject(&["repair", value])?;
        oracle.reject(&["clean", value])?;
    }
    oracle.finish();
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["status"])?;
    fixture.sd_success(&["doctor"])?;
    fixture.sd_success(&["opened"])?;
    Ok(())
}

#[test]
fn p2_fuzz_changelist_and_path_selectors() -> TestResult {
    let fixture = GoldenFixture::new("p2-fuzz")?;
    fixture.sd_success(&["init"])?;
    fixture.sd_success(&["change", "seed-pending"])?;
    let mut oracle = BoundaryOracle::new(&fixture)?;
    for name in ["", "bad name", "../outside", "bad\0name"] {
        oracle.reject(&["change", name])?;
    }
    let outside = fixture.outside.to_string_lossy();
    for path in [
        "../../outside",
        "..\\..\\outside",
        outside.as_ref(),
        "bad\0name",
    ] {
        oracle.reject(&["move", "tracked.txt", path])?;
        oracle.reject(&["revert", path])?;
    }
    for value in &hostile_pool(0x5032_0002, &fixture.outside) {
        oracle.reject(&["reword", "-c", value, "-d", "boundary description"])?;
        oracle.reject(&["assign", "-c", value, "tracked.txt"])?;
        oracle.reject(&["remove", value])?;
    }
    oracle.finish();
    fixture.sd_success(&["change", "valid-feature"])?;
    fs::write(fixture.root.join("tracked.txt"), "valid fuzz edit\n")?;
    fixture.sd_success(&["assign", "-c", "valid-feature", "tracked.txt"])?;
    fixture.sd_success(&["move", "tracked.txt", "valid-moved.txt"])?;
    let status = fixture.sd_success(&["status"])?;
    assert_ne!(status["summary"]["clean"], true);
    Ok(())
}

#[test]
fn p3_fuzz_inspection_rev_and_diff_selectors() -> TestResult {
    let fixture = GoldenFixture::new("p3-fuzz")?;
    fixture.sd_success(&["init"])?;
    let mut oracle = BoundaryOracle::new(&fixture)?;
    for value in &hostile_pool(0x5033_0003, &fixture.outside) {
        oracle.reject(&["describe", value])?;
        oracle.reject(&["diff", "-r", value])?;
        if !matches!(value.as_str(), "stat" | "patch" | "full") {
            oracle.reject(&["diff", "-v", value])?;
        }
        // WHY: An empty files selector means all tracked paths, not a missing path.
        if !value.is_empty() {
            oracle.check(&["print", value], BoundaryResponse::PrintErrors)?;
            oracle.check(&["files", value], BoundaryResponse::EmptyList)?;
        }
    }
    for value in ["", "-v", "summary", "compact"] {
        oracle.reject(&["diff", "-v", value])?;
    }
    for value in ["-X", "not-a-count", "18446744073709551616"] {
        oracle.reject(&["history", "-m", value])?;
    }
    for value in ["", "bad name", "../outside", "bad\0name"] {
        oracle.reject(&["chunk", "-c", value, "tracked.txt:1-1"])?;
    }
    oracle.finish();
    fixture.sd_success(&["diff"])?;
    fixture.sd_success(&["diff", "-v", "stat"])?;
    fixture.sd_success(&["diff", "-v", "patch"])?;
    fixture.sd_success(&["describe", "HEAD"])?;
    fixture.sd_success(&["print", "tracked.txt"])?;
    fixture.sd_success(&["files", "tracked.txt"])?;
    fixture.sd_success(&["history"])?;
    Ok(())
}

#[test]
fn p4_fuzz_conflict_and_resolve_inputs() -> TestResult {
    let fixture = GoldenFixture::new("p4-fuzz")?;
    fixture.sd_success(&["init"])?;
    let mut oracle = BoundaryOracle::new(&fixture)?;
    for value in &hostile_pool(0x5034_0004, &fixture.outside) {
        oracle.reject(&["resolve", value, "-r", "mine"])?;
        oracle.reject(&["merge", value])?;
    }
    for command in ["conflicts", "continue", "abort"] {
        oracle.reject(&[command, "../../outside"])?;
        oracle.reject(&[command, "-X"])?;
    }
    oracle.finish();
    let conflicts = fixture.sd_success(&["conflicts"])?;
    assert!(conflicts.is_array());
    Ok(())
}

#[test]
fn p5_fuzz_stream_and_remote_names() -> TestResult {
    let fixture = GoldenFixture::new("p5-fuzz")?;
    let bare = fixture.base.join("origin.git");
    bare_remote(&fixture.root, &bare)?;
    set_origin(&fixture.root, &bare)?;
    fixture.sd_success(&["init"])?;
    let mut oracle = BoundaryOracle::new(&fixture)?;
    for value in &hostile_pool(0x5035_0005, &fixture.outside) {
        oracle.reject(&["stream", "switch", value])?;
        oracle.reject(&["stream", "delete", value])?;
        oracle.reject(&["push", "-R", value])?;
        oracle.reject(&["pull", "-R", value])?;
    }
    for name in ["", "stream name;$(echo fuzz)", "../outside", "bad\0name"] {
        oracle.reject(&["stream", "create", name])?;
    }
    for target in ["", "origin/", "/main", "origin;$(echo fuzz)", "bad\0name"] {
        oracle.reject(&["stream", "bind", target])?;
    }
    oracle.finish();
    fixture.sd_success(&["stream", "bind", "origin/main"])?;
    fixture.sd_success(&["stream", "create", "valid-stream"])?;
    fixture.sd_success(&["stream", "switch", "valid-stream"])?;
    let streams = fixture.sd_success(&["stream"])?;
    assert!(streams.is_array());
    fixture.sd_success(&["stream", "switch", "default"])?;
    Ok(())
}

#[test]
fn p6_fuzz_pack_shelf_label_inputs() -> TestResult {
    let fixture = GoldenFixture::new("p6-fuzz")?;
    fixture.sd_success(&["init"])?;
    // WHY: Shelf commands acquire an advisory lock at .sd/shelves/.lock before validating arguments; pre-create it so the snapshot catches real shelf-state writes.
    let shelves_dir = fixture.root.join(".sd").join("shelves");
    fs::create_dir_all(&shelves_dir)?;
    fs::write(shelves_dir.join(".lock"), b"")?;
    let malformed = fixture.base.join("malformed.dpk");
    fs::write(&malformed, b"not a dpk archive")?;
    let malformed = malformed.to_string_lossy();
    let mut oracle = BoundaryOracle::new(&fixture)?;
    oracle.reject(&["apply", &malformed])?;
    oracle.reject(&["pack", "-i", &malformed])?;
    oracle.reject(&["pack", "-r", "HEAD", "-o", "not-a-backup.dpk"])?;
    oracle.reject(&["pack", "-u", "-r", "HEAD"])?;
    oracle.reject(&["pack", "-u", "-r", "HEAD", "-o", "inside.dpk"])?;
    oracle.reject(&["pack", "-u", "-s", ".", "-o", &malformed])?;
    oracle.reject(&["pack", "-u", "default", "-o", &malformed])?;
    for value in &hostile_pool(0x5036_0006, &fixture.outside) {
        oracle.reject(&["shelf", "save", value])?;
        oracle.reject(&["shelf", "show", value])?;
        oracle.check(&["labels", value], BoundaryResponse::EmptyList)?;
    }
    for id in ["-X", "../../outside", "bad\0id", "missing-shelf"] {
        oracle.reject(&["shelf", "restore", id])?;
        oracle.reject(&["shelf", "delete", id])?;
    }
    for name in [
        "",
        "label with spaces",
        "refs/tags/../../outside",
        "bad\0name",
    ] {
        oracle.reject(&["label", name])?;
    }
    oracle.finish();
    fixture.sd_success(&["change", "valid-pack"])?;
    fs::write(fixture.root.join("tracked.txt"), "valid pack payload\n")?;
    fixture.sd_success(&["assign", "-c", "valid-pack", "tracked.txt"])?;
    let package = fixture.base.join("valid.dpk");
    fixture.sd_success(&[
        "pack",
        "valid-pack",
        "-o",
        package.to_string_lossy().as_ref(),
    ])?;
    assert!(package.exists());
    fixture.sd_success(&["shelf", "save", "valid-pack"])?;
    fixture.sd_success(&["label", "valid-label"])?;
    fixture.sd_success(&["labels", "valid-*"])?;
    Ok(())
}

#[test]
fn p7_fuzz_recovery_journal_report_inputs() -> TestResult {
    let fixture = GoldenFixture::new("p7-fuzz")?;
    fixture.sd_success(&["init"])?;
    let malformed = fixture.base.join("malformed-recovery.zip");
    let mut archive = ZipWriter::new(fs::File::create(&malformed)?);
    archive.start_file("manifest.json", SimpleFileOptions::default())?;
    archive.write_all(br#"{"kind":"#)?;
    archive.finish()?;

    let mut oracle = BoundaryOracle::new(&fixture)?;
    oracle.check(
        &["recovery", "import", "-i", &malformed.to_string_lossy()],
        BoundaryResponse::Diagnostic("invalid recovery manifest"),
    )?;
    for value in &hostile_pool(0x5037_0007, &fixture.outside) {
        oracle.reject(&["journal", "-m", value])?;
        oracle.reject(&["report", "inspect", value])?;
    }
    for value in ["-X", "../../outside", "bad\0name"] {
        oracle.reject(&["recovery", "scan", value])?;
        oracle.reject(&["recovery", "export", value])?;
        oracle.reject(&["hooks", "rebind", value])?;
        oracle.reject(&["report", "create", value])?;
    }
    oracle.finish();
    fixture.sd_success(&["journal"])?;
    fixture.sd_success(&["hooks", "status"])?;
    fixture.sd_success(&["recovery", "scan"])?;
    fixture.sd_success(&["report", "create"])?;
    Ok(())
}

#[test]
fn p8_fuzz_cli_flags_config_and_schema_inputs() -> TestResult {
    let fixture = GoldenFixture::new("p8-fuzz")?;
    fixture.sd_success(&["init"])?;
    let mut oracle = BoundaryOracle::new(&fixture)?;
    for flag in ["--long-flag", "-ab"] {
        oracle.check(
            &[flag, "status"],
            BoundaryResponse::Diagnostic("not allowed"),
        )?;
    }
    for value in &hostile_pool(0x5038_0008, &fixture.outside) {
        oracle.reject(&["-g", value, "status"])?;
        oracle.reject(&["config", "set", "sidequest.enabled", value])?;
        oracle.reject(&["config", "get", value])?;
        oracle.check(&["schema", value], BoundaryResponse::EmptySchema)?;
    }
    for value in ["-X", "refs/heads/../../outside", "bad\0name"] {
        oracle.reject(&["help", value])?;
        oracle.reject(&["dev", "git-interlock", "status", value])?;
        oracle.reject(&["sidequest", value])?;
    }
    let malformed_config = fixture.root.join(".sd/config.json");
    fs::write(&malformed_config, br#"{"sidequest":"#)?;
    let mut malformed_oracle = BoundaryOracle::new(&fixture)?;
    malformed_oracle.check(
        &["config", "get", "user.name"],
        BoundaryResponse::Diagnostic("could not parse config"),
    )?;
    malformed_oracle.finish();
    fs::remove_file(malformed_config)?;
    oracle.finish();
    fixture.sd_success(&["schema"])?;
    fixture.sd_success(&["help"])?;
    fixture.sd_success(&["config", "set", "user.name", "Valid Golden User"])?;
    let configured = fixture.sd_success(&["config", "get", "user.name"])?;
    assert!(configured.is_array());
    fixture.sd_success(&["dev", "git-interlock", "status"])?;
    fixture.sd_success(&["sidequest", "status"])?;
    let status = fixture.sd_success(&["status"])?;
    assert_eq!(status["summary"]["stream"], "default");
    Ok(())
}
