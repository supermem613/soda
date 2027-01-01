use std::cell::RefCell;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::{json, Value};
use soda_rs::sidecar::PendingState;
use soda_rs::workspace_paths::WorkspacePaths;
use uuid::Uuid;

use crate::support::oracle::{
    assert_calibration_fails, diff_tree_digests, explore_bfs, run_history, snapshot_tree_digests,
    Law, LawViolation, OracleDriver, ReachabilityTracker, StateMachine, TreeDigests, WriteEvent,
};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct GoldenFixture {
    base: PathBuf,
    root: PathBuf,
    home: PathBuf,
}

impl GoldenFixture {
    fn new(initial_files: &[(&str, &str)]) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("soda-golden-p1-p4-{}", Uuid::new_v4()));
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;
        fs::write(home.join("empty.gitconfig"), "")?;

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&root, &options)?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Golden Oracle")?;
            config.set_str("user.email", "golden-oracle@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }

        for (relative, content) in initial_files {
            let full = root.join(relative);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(full, content)?;
        }

        let mut index = repository.index()?;
        index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::new(
            "Golden Oracle",
            "golden-oracle@example.invalid",
            &Time::new(1_700_000_000, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Golden oracle seed",
            &tree,
            &[],
        )?;
        Ok(Self { base, root, home })
    }

    fn sd_raw(&self, args: &[&str]) -> (i32, String, String) {
        crate::support::native_cli::run_in_process_cli(&self.root, &self.home, args)
    }

    fn sd_json(&self, args: &[&str]) -> TestResult<Value> {
        let (code, stdout, stderr) = self.sd_raw(args);
        if code != 0 {
            return Err(format!("sd {:?} failed: stdout={stdout} stderr={stderr}", args).into());
        }
        let envelope: Value = serde_json::from_str(&stdout)
            .map_err(|error| format!("sd {:?} invalid JSON: {error}; stdout={stdout}", args))?;
        if envelope["ok"].as_bool() != Some(true) {
            return Err(format!("sd {:?} returned ok!=true: {envelope}", args).into());
        }
        Ok(envelope["data"].clone())
    }

    fn write(&self, relative: &str, content: &str) -> TestResult {
        let full = self.root.join(relative);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(full, content)?;
        Ok(())
    }

    fn read(&self, relative: &str) -> TestResult<String> {
        Ok(fs::read_to_string(self.root.join(relative))?)
    }

    fn snapshot_root(&self) -> TestResult<TreeDigests> {
        Ok(snapshot_tree_digests(&self.root)?)
    }

    fn snapshot_sd(&self) -> TestResult<Option<TreeDigests>> {
        let sd = self.root.join(".sd");
        if sd.is_dir() {
            Ok(Some(snapshot_tree_digests(&sd)?))
        } else {
            Ok(None)
        }
    }

    fn worktree_events(&self, before: &TreeDigests, after: &TreeDigests) -> Vec<WriteEvent> {
        diff_tree_digests(before, after)
            .into_iter()
            .filter(|event| {
                let path = event_path(event).replace('\\', "/");
                !path.starts_with(".git/")
                    && path != ".git"
                    && !path.starts_with(".sd/")
                    && path != ".sd"
            })
            .collect()
    }

    fn sd_events(before: Option<&TreeDigests>, after: Option<&TreeDigests>) -> Vec<WriteEvent> {
        match (before, after) {
            (None, None) => Vec::new(),
            (None, Some(after)) => after
                .keys()
                .map(|path| WriteEvent::Created(path.to_string_lossy().into_owned()))
                .collect(),
            (Some(before), None) => before
                .keys()
                .map(|path| WriteEvent::Deleted(path.to_string_lossy().into_owned()))
                .collect(),
            (Some(before), Some(after)) => diff_tree_digests(before, after),
        }
    }

    fn head_id(&self) -> TestResult<String> {
        let repository = Repository::open(&self.root)?;
        let oid = repository.head()?.peel_to_commit()?.id().to_string();
        Ok(oid)
    }

    fn streams_json(&self) -> TestResult<Value> {
        let bytes = fs::read(self.root.join(".sd").join("streams.json"))?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

impl Drop for GoldenFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn event_path(event: &WriteEvent) -> &str {
    match event {
        WriteEvent::Created(path) | WriteEvent::Modified(path) | WriteEvent::Deleted(path) => path,
    }
}

fn state_events(before: Option<&TreeDigests>, after: Option<&TreeDigests>) -> Vec<WriteEvent> {
    GoldenFixture::sd_events(before, after)
        .into_iter()
        .filter(|event| !Path::new(event_path(event)).starts_with("journal"))
        .collect()
}

fn violation(law_id: &str, detail: impl Into<String>, step_index: usize) -> LawViolation {
    LawViolation {
        law_id: law_id.to_owned(),
        detail: detail.into(),
        step_index,
    }
}

fn require(
    condition: bool,
    law_id: &str,
    detail: impl FnOnce() -> String,
) -> Result<(), LawViolation> {
    if condition {
        Ok(())
    } else {
        Err(violation(law_id, detail(), 0))
    }
}

fn history_error(error: LawViolation) -> std::io::Error {
    std::io::Error::other(format!(
        "{} at step {}: {}",
        error.law_id, error.step_index, error.detail
    ))
}

fn laws_for(path_id: &str, rows: &[(&str, &str, &str, &[&str])]) -> Vec<Law> {
    rows.iter()
        .map(|(id, statement, authority, limits)| Law {
            id: (*id).to_owned(),
            path_id: path_id.to_owned(),
            statement: (*statement).to_owned(),
            authority: (*authority).to_owned(),
            limits: limits.iter().map(|limit| (*limit).to_owned()).collect(),
        })
        .collect()
}

fn p1_laws() -> Vec<Law> {
    laws_for(
        "P1",
        &[
            (
                "P1-L1",
                "Status before init reports an uninitialized repository and never creates .sd.",
                "golden_paths P1; status lifecycle",
                &["bounded pre-init worktree"],
            ),
            (
                "P1-L2",
                "Init creates .sd and makes later lifecycle status initialized.",
                "golden_paths P1; init lifecycle",
                &["one seeded repository"],
            ),
            (
                "P1-L3",
                "Clean removes untracked files and directories without deleting tracked files.",
                "golden_paths P1; clean operation",
                &[".git and .sd protected"],
            ),
            (
                "P1-L4",
                "Uninit removes .sd cleanly after lifecycle teardown.",
                "golden_paths P1; uninit lifecycle",
                &["Git repository remains"],
            ),
        ],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum P1Action {
    Status,
    Init,
    SeedClean,
    Clean,
    Uninit,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct P1State {
    initialized: bool,
    ever_initialized: bool,
    sd_exists: bool,
    tracked_content: &'static str,
    untracked_present: bool,
    last_action: Option<P1Action>,
}

impl P1State {
    fn new() -> Self {
        Self {
            initialized: false,
            ever_initialized: false,
            sd_exists: false,
            tracked_content: "tracked baseline\n",
            untracked_present: false,
            last_action: None,
        }
    }
}

struct P1StateMachine {
    broken: bool,
}

impl StateMachine for P1StateMachine {
    type State = P1State;
    type Action = P1Action;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![P1State::new()]
    }

    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
        let mut actions = vec![P1Action::Status];
        if state.initialized {
            actions.extend([P1Action::SeedClean, P1Action::Clean, P1Action::Uninit]);
        } else {
            actions.push(P1Action::Init);
        }
        actions
    }

    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
        let mut next = state.clone();
        next.last_action = Some(*action);
        match action {
            P1Action::Status => {
                if self.broken && !state.ever_initialized {
                    next.sd_exists = true;
                }
            }
            P1Action::Init => {
                next.initialized = true;
                next.ever_initialized = true;
                next.sd_exists = true;
            }
            P1Action::SeedClean => {
                next.tracked_content = "tracked retained\n";
                next.untracked_present = true;
            }
            P1Action::Clean => next.untracked_present = false,
            P1Action::Uninit => {
                next.initialized = false;
                next.sd_exists = false;
            }
        }
        next
    }

    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
        let mut failures = Vec::new();
        if !state.ever_initialized && (state.initialized || state.sd_exists) {
            failures.push(violation(
                "P1-L1",
                "pre-init status created workspace state",
                step_index,
            ));
        }
        if state.last_action == Some(P1Action::Init) && (!state.initialized || !state.sd_exists)
            || state.initialized && !state.sd_exists
        {
            failures.push(violation(
                "P1-L2",
                "initialized workspace lacks .sd",
                step_index,
            ));
        }
        if state.last_action == Some(P1Action::Clean) && state.untracked_present
            || state.tracked_content.is_empty()
        {
            failures.push(violation(
                "P1-L3",
                "clean did not preserve tracked files or remove junk",
                step_index,
            ));
        }
        if state.ever_initialized && !state.initialized && state.sd_exists
            || state.last_action == Some(P1Action::Uninit) && state.initialized
        {
            failures.push(violation(
                "P1-L4",
                "uninit left workspace state",
                step_index,
            ));
        }
        failures
    }
}

#[test]
fn p1_spec_bfs_and_calibration() -> TestResult {
    let laws = p1_laws();
    assert_eq!(laws.len(), 4);
    let valid = P1StateMachine { broken: false };
    let report = explore_bfs(&valid, 64, 8).map_err(|counterexample| {
        std::io::Error::other(format!("P1 BFS violation: {:?}", counterexample.violation))
    })?;
    assert!(report.visited_states > 4 && report.max_depth_reached >= 4);
    assert_calibration_fails("p1-broken-lifecycle", "P1-L1", || {
        let broken = P1StateMachine { broken: true };
        match explore_bfs(&broken, 64, 8) {
            Err(counterexample) => {
                assert_eq!(counterexample.trace, [P1Action::Status]);
                Err(counterexample.violation)
            }
            Ok(_) => Ok(()),
        }
    });
    Ok(())
}

#[derive(Clone, Debug)]
struct P1Observed {
    code: i32,
    stdout: String,
    stderr: String,
    sd_exists: bool,
    tracked_content: Option<String>,
    junk_file: bool,
    junk_dir: bool,
    work_events: Vec<WriteEvent>,
    sd_events: Vec<WriteEvent>,
}

struct P1OracleDriver {
    fixture: GoldenFixture,
    tracker: RefCell<ReachabilityTracker>,
}

impl P1OracleDriver {
    fn new() -> TestResult<Self> {
        Ok(Self {
            fixture: GoldenFixture::new(&[("tracked.txt", "tracked baseline\n")])?,
            tracker: RefCell::new(ReachabilityTracker::new()),
        })
    }
}

impl OracleDriver for P1OracleDriver {
    type ModelState = P1State;
    type Action = P1Action;
    type Observed = P1Observed;

    fn reset(&mut self) {}

    fn apply_model(&mut self, state: &mut Self::ModelState, action: &Self::Action) {
        *state = P1StateMachine { broken: false }.step(state, action);
    }

    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
        let before_root = self.fixture.snapshot_root().expect("P1 worktree snapshot");
        let before_sd = self.fixture.snapshot_sd().expect("P1 .sd snapshot");
        let (code, stdout, stderr) = match action {
            P1Action::Status => self.fixture.sd_raw(&["status"]),
            P1Action::Init => self.fixture.sd_raw(&["init"]),
            P1Action::SeedClean => {
                self.fixture
                    .write("tracked.txt", "tracked retained\n")
                    .expect("P1 tracked edit");
                self.fixture
                    .write("junk.tmp", "untracked\n")
                    .expect("P1 untracked seed");
                self.fixture
                    .write("junk-dir/seed.tmp", "untracked directory\n")
                    .expect("P1 untracked directory seed");
                (0, String::new(), String::new())
            }
            P1Action::Clean => self.fixture.sd_raw(&["clean"]),
            P1Action::Uninit => self.fixture.sd_raw(&["uninit"]),
        };
        let after_root = self.fixture.snapshot_root().expect("P1 worktree snapshot");
        let after_sd = self.fixture.snapshot_sd().expect("P1 .sd snapshot");
        P1Observed {
            code,
            stdout,
            stderr,
            sd_exists: self.fixture.root.join(".sd").exists(),
            tracked_content: self.fixture.read("tracked.txt").ok(),
            junk_file: self.fixture.root.join("junk.tmp").exists(),
            junk_dir: self.fixture.root.join("junk-dir").exists(),
            work_events: self.fixture.worktree_events(&before_root, &after_root),
            sd_events: GoldenFixture::sd_events(before_sd.as_ref(), after_sd.as_ref()),
        }
    }

    fn check_step(
        &self,
        model: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation> {
        let action = model.last_action.expect("P1 model action");
        let law = match action {
            P1Action::Status if !model.ever_initialized => "P1-L1",
            P1Action::Init | P1Action::Status if model.initialized => "P1-L2",
            P1Action::SeedClean | P1Action::Clean => "P1-L3",
            _ => "P1-L4",
        };
        require(observed.code == 0, law, || {
            format!(
                "{action:?} failed: stdout={} stderr={}",
                observed.stdout, observed.stderr
            )
        })?;
        require(
            observed.sd_exists == model.sd_exists
                && observed.tracked_content.as_deref() == Some(model.tracked_content)
                && observed.junk_file == model.untracked_present
                && observed.junk_dir == model.untracked_present,
            law,
            || format!("unexpected lifecycle state: model={model:?}, observed={observed:?}"),
        )?;
        match action {
            P1Action::Status => {
                let status: Value = serde_json::from_str(&observed.stdout)
                    .map_err(|error| violation(law, format!("invalid status JSON: {error}"), 0))?;
                require(
                    status["ok"] == true
                        && status["data"]["summary"]["initialized"].as_bool()
                            == Some(model.initialized)
                        && observed.work_events.is_empty()
                        && (model.initialized || observed.sd_events.is_empty()),
                    law,
                    || format!("wrong lifecycle status or unexpected writes: {observed:?}"),
                )?;
            }
            P1Action::Init | P1Action::Uninit => {
                let event = if action == P1Action::Init {
                    WriteEvent::Created("meta.json".to_owned())
                } else {
                    WriteEvent::Deleted("meta.json".to_owned())
                };
                require(
                    observed.work_events.is_empty() && observed.sd_events.contains(&event),
                    law,
                    || format!("expected {event:?} without worktree writes: {observed:?}"),
                )?;
                if action == P1Action::Init {
                    return Ok(());
                }
            }
            P1Action::SeedClean => return Ok(()),
            P1Action::Clean => {
                require(
                    observed.work_events.len() == 2
                        && observed.work_events.iter().all(|event| {
                            matches!(
                                event, WriteEvent::Deleted(path)
                                    if Path::new(path) == Path::new("junk.tmp")
                                        || Path::new(path) == Path::new("junk-dir/seed.tmp")
                            )
                        }),
                    law,
                    || format!("clean did not delete exactly the seeded junk: {observed:?}"),
                )?;
            }
        }
        self.tracker.borrow_mut().record_law(law);
        Ok(())
    }
}

#[test]
fn p1_oracle_write_trace() -> TestResult {
    let laws = p1_laws();
    assert!(laws.iter().all(|law| law.path_id == "P1"));
    let mut driver = P1OracleDriver::new()?;
    assert!(!driver.fixture.root.join(".sd").exists());
    let initial_head = driver.fixture.head_id()?;
    let actions = [
        P1Action::Status,
        P1Action::Init,
        P1Action::Status,
        P1Action::SeedClean,
        P1Action::Clean,
        P1Action::Uninit,
        P1Action::Status,
    ];
    run_history(&mut driver, P1State::new(), &actions).map_err(history_error)?;
    assert_eq!(driver.fixture.head_id()?, initial_head);
    driver
        .tracker
        .borrow()
        .assert_all_reached(&["P1-L1", "P1-L2", "P1-L3", "P1-L4"])?;
    Ok(())
}

#[test]
fn p1_uninit_refuses_managed_hooks_without_provenance_and_init_rolls_back_fresh_sd() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "hello\n")])?;
    fixture.sd_json(&["init"])?;
    let sd_dir = fixture.root.join(".sd");
    fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
    Repository::open(&fixture.root)?
        .config()?
        .set_str("core.hooksPath", ".sd/git-hooks")?;
    let (uninit_code, uninit_out, _) = fixture.sd_raw(&["uninit"]);
    assert_eq!(uninit_code, 1, "uninit must refuse: {uninit_out}");
    assert!(sd_dir.is_dir(), "refused uninit must keep .sd intact");
    fs::remove_dir_all(&sd_dir)?;
    let (init_code, init_out, _) = fixture.sd_raw(&["init"]);
    assert_eq!(init_code, 1, "init must refuse dangling hooks: {init_out}");
    assert!(!sd_dir.exists(), "failed init must roll back new .sd");
    Ok(())
}

#[test]
fn p1_status_honors_attributes_and_capture_leaves_its_result_unchanged() -> TestResult {
    let fixture = GoldenFixture::new(&[
        ("plain/a.txt", "one\n"),
        (
            "encoded/.gitattributes",
            "*.txt working-tree-encoding=UTF-16LE\n",
        ),
        ("encoded/same.txt", "same\n"),
        ("encoded/edited.txt", "before\n"),
    ])?;
    fixture.sd_json(&["init"])?;
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    fs::write(fixture.root.join("plain/a.txt"), "one\ntwo\n")?;
    fs::write(fixture.root.join("encoded/same.txt"), utf16("same\n"))?;
    fs::write(fixture.root.join("encoded/edited.txt"), utf16("after\n"))?;

    let paths = |args: &[&str]| -> TestResult<Vec<String>> {
        let status = fixture.sd_json(args)?;
        let mut paths = status["files"]
            .as_array()
            .ok_or("status files")?
            .iter()
            .filter_map(|file| file["path"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        paths.sort();
        Ok(paths)
    };
    let expected = vec!["encoded/edited.txt".to_owned(), "plain/a.txt".to_owned()];
    assert_eq!(paths(&["status"])?, expected);
    assert_eq!(paths(&["status", "-z"])?, expected);
    Ok(())
}

/// Each metadata write flushes to disk, so `lastUsed` changes at most one time per day.
#[test]
fn p1_metadata_is_written_once_per_day_and_not_by_every_command() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    let meta_path = fixture.root.join(".sd").join("meta.json");
    // The first commands can still fill in repository facts.
    fixture.sd_json(&["change", "settle"])?;
    let settled = fs::read(&meta_path)?;
    fs::write(fixture.root.join("tracked.txt"), "edit\n")?;
    fixture.sd_json(&["submit", "-d", "same day"])?;
    assert_eq!(
        fs::read(&meta_path)?,
        settled,
        "a command on the same day must not rewrite metadata"
    );

    let mut metadata: Value = serde_json::from_slice(&settled)?;
    let recorded: u64 = metadata["lastUsed"].as_str().ok_or("lastUsed")?.parse()?;
    let two_days_ago = recorded - 2 * 24 * 60 * 60 * 1_000;
    metadata["lastUsed"] = two_days_ago.to_string().into();
    fs::write(&meta_path, serde_json::to_vec_pretty(&metadata)?)?;
    fixture.sd_json(&["change", "next-day"])?;
    let refreshed: Value = serde_json::from_slice(&fs::read(&meta_path)?)?;
    let updated: u64 = refreshed["lastUsed"].as_str().ok_or("lastUsed")?.parse()?;
    assert!(updated >= recorded, "{refreshed}");
    assert_eq!(refreshed["repoId"], metadata["repoId"]);
    Ok(())
}

/// Setup shares one open repository between its steps. It opened the repository 7 times before.
#[test]
fn p2_init_shares_one_open_repository_and_still_installs_the_hooks() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "hello\n")])?;
    let (code, stdout, stderr) = fixture.sd_raw(&["init", "-z"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    let envelope: Value = serde_json::from_str(&stdout)?;
    let phases = envelope["performance"]["phases"]
        .as_array()
        .ok_or("init phases")?;
    // The setup of every command opens the repository before `init` itself starts.
    let started = phases
        .iter()
        .find(|phase| phase["name"] == "runtime:command")
        .and_then(|phase| phase["startMs"].as_f64())
        .ok_or("command phase")?;
    let opens: u64 = phases
        .iter()
        .filter(|phase| {
            phase["name"] == "git:open"
                && phase["startMs"]
                    .as_f64()
                    .is_some_and(|start| start >= started)
        })
        .filter_map(|phase| phase["count"].as_u64())
        .sum();
    assert!((1..=4).contains(&opens), "{opens} opens: {envelope}");

    let interlock = fixture.sd_json(&["dev", "git-interlock", "status"])?;
    assert_eq!(interlock["enabled"], true, "{interlock}");
    let streams = fixture.streams_json()?;
    assert!(streams.to_string().contains("main"), "{streams}");
    Ok(())
}

/// Capture must name the slow steps of the commands that change history and conflicts.
/// The default pull replays the local commits, and only `-M merge` opens a merge transaction.
#[test]
fn p4_refused_rebase_pull_opens_no_transaction_but_a_merge_pull_does() -> TestResult {
    let fixture = GoldenFixture::new(&[("shared.txt", "base\n")])?;
    let bare = fixture.base.join("origin.git");
    let source = fixture.root.to_str().ok_or("fixture path")?;
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(source, &bare)?;
    let repository = Repository::open(&fixture.root)?;
    repository.remote("origin", bare.to_str().ok_or("remote path")?)?;
    fixture.sd_json(&["init"])?;
    fixture.sd_json(&["pull"])?;

    // The remote gets a different version of the same line.
    let remote = Repository::open_bare(&bare)?;
    let parent = remote.head()?.peel_to_commit()?;
    let mut tree = remote.treebuilder(Some(&parent.tree()?))?;
    tree.insert("shared.txt", remote.blob(b"incoming\n")?, 0o100_644)?;
    let tree = remote.find_tree(tree.write()?)?;
    let author = parent.author();
    remote.commit(
        Some("HEAD"),
        &author,
        &author,
        "incoming",
        &tree,
        &[&parent],
    )?;
    fixture.write("shared.txt", "local\n")?;
    fixture.sd_json(&["submit", "-d", "local"])?;
    let local = fixture.head_id()?;

    let (code, refused, _) = fixture.sd_raw(&["pull"]);
    assert_eq!(code, 1, "{refused}");
    let refused: Value = serde_json::from_str(&refused)?;
    assert_eq!(refused["detail"]["code"], "conflict", "{refused}");
    assert_eq!(fixture.head_id()?, local);
    assert_eq!(fixture.read("shared.txt")?, "local\n");
    let (code, output, _) = fixture.sd_raw(&["abort"]);
    assert_ne!(code, 0, "nothing may be open: {output}");

    let merged = fixture.sd_json(&["pull", "-M", "merge"])?;
    assert_eq!(merged[0]["status"], "conflicted", "{merged}");
    let conflicts = fixture.sd_json(&["conflicts"])?;
    assert!(conflicts.to_string().contains("shared.txt"), "{conflicts}");
    fixture.sd_json(&["abort"])?;
    assert_eq!(fixture.head_id()?, local);
    assert_eq!(fixture.read("shared.txt")?, "local\n");
    Ok(())
}

#[test]
fn p2_p3_p4_performance_capture_names_undo_diff_and_merge_steps() -> TestResult {
    let fixture = GoldenFixture::new(&[("shared.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    let captured = |args: &[&str], expected: &[&str]| -> TestResult {
        let mut command = args.to_vec();
        command.push("-z");
        let (_, stdout, stderr) = fixture.sd_raw(&command);
        let envelope: Value = serde_json::from_str(&stdout)
            .map_err(|error| format!("{args:?}: {error}\n{stdout}\n{stderr}"))?;
        let report = &envelope["performance"];
        for name in expected {
            assert!(
                report["phases"]
                    .as_array()
                    .is_some_and(|phases| phases.iter().any(|phase| phase["name"] == *name)),
                "{args:?} is missing {name}: {report}"
            );
        }
        Ok(())
    };
    fixture.sd_json(&["stream", "create", "other"])?;
    fixture.sd_json(&["stream", "create", "mine"])?;
    fixture.sd_json(&["stream", "switch", "other"])?;
    fs::write(fixture.root.join("shared.txt"), "other\n")?;
    fixture.sd_json(&["submit", "-d", "other"])?;
    fixture.sd_json(&["stream", "switch", "mine"])?;
    fs::write(fixture.root.join("shared.txt"), "mine\n")?;
    captured(&["diff"], &["diff:render-file"])?;
    fixture.sd_json(&["submit", "-d", "mine"])?;

    captured(&["merge", "other"], &["merge:start"])?;
    captured(&["merge", "abort"], &["merge:abort"])?;
    fixture.sd_raw(&["merge", "other"]);
    fs::write(fixture.root.join("shared.txt"), "both\n")?;
    captured(&["resolve", "shared.txt"], &["resolve:apply"])?;
    captured(&["continue"], &["merge:continue", "merge:advance-head"])?;

    captured(
        &["move", "shared.txt", "moved.txt"],
        &["move:rename-files", "undo:record"],
    )?;
    let undoable = fixture.sd_json(&["journal", "undoable"])?;
    let event = undoable["operations"][0]["eventId"]
        .as_str()
        .ok_or_else(|| format!("no undoable event: {undoable}"))?;
    captured(&["undo", event], &["undo:restore"])
}

#[test]
fn p1_scoped_opened_and_chunks_reconcile_only_matching_subtree() -> TestResult {
    let fixture = GoldenFixture::new(&[
        ("dir/top.txt", "one\n"),
        ("dir/sub/deep.txt", "two\n"),
        ("other/sibling.txt", "three\n"),
    ])?;
    fixture.sd_json(&["init"])?;
    fs::write(fixture.root.join("dir/top.txt"), "one\nedit\n")?;
    fs::write(fixture.root.join("dir/sub/deep.txt"), "two\nedit\n")?;
    fs::write(fixture.root.join("other/sibling.txt"), "three\nedit\n")?;

    let opened_star = fixture.sd_json(&["opened", "./dir/*"])?;
    let opened_paths: Vec<&str> = opened_star["changelists"]
        .as_array()
        .map(|changelists| {
            changelists
                .iter()
                .filter_map(|cl| cl["files"].as_array())
                .flat_map(|items| items.iter())
                .filter_map(|item| item["path"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(opened_paths, vec!["dir/top.txt"]);

    let chunks_ellipsis = fixture.sd_json(&["chunks", "./dir/..."])?;
    let chunk_paths: Vec<&str> = chunks_ellipsis
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["path"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(chunk_paths, vec!["dir/sub/deep.txt", "dir/top.txt"]);
    Ok(())
}

fn p2_laws() -> Vec<Law> {
    laws_for(
        "P2",
        &[
            (
                "P2-L1",
                "Modified worktree files auto-track into default pending changelist.",
                "golden_paths P2; status and opened",
                &["seeded tracked files"],
            ),
            (
                "P2-L2",
                "Assign/move remove paths from default while preserving file content.",
                "golden_paths P2; assign and move",
                &["named CL ownership"],
            ),
            (
                "P2-L3",
                "Submit commits only the targeted changelist and clears its pending state.",
                "golden_paths P2; submit",
                &["one target CL"],
            ),
            (
                "P2-L4",
                "Unsubmit restores the unpublished commit into pending state.",
                "golden_paths P2; unsubmit",
                &["single submitted commit"],
            ),
        ],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum P2Action {
    Change,
    Assign,
    Move,
    Remove,
    Revert,
    Submit,
    RevertSibling,
    Unsubmit,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct P2State {
    default_a: bool,
    named_path: Option<&'static str>,
    pending_delete_c: bool,
    sibling_pending: bool,
    work_a: Option<&'static str>,
    work_b: Option<&'static str>,
    head_has_b: bool,
    restored_b: bool,
    last_action: Option<P2Action>,
}

const P2_EDIT: &str = "named content\n";

impl P2State {
    fn new() -> Self {
        Self {
            default_a: false,
            named_path: None,
            pending_delete_c: false,
            sibling_pending: true,
            work_a: Some("a baseline\n"),
            work_b: None,
            head_has_b: false,
            restored_b: false,
            last_action: None,
        }
    }
}

struct P2StateMachine {
    broken: bool,
}

impl StateMachine for P2StateMachine {
    type State = P2State;
    type Action = P2Action;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![P2State::new()]
    }

    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
        if state.head_has_b {
            if state.sibling_pending {
                vec![P2Action::RevertSibling]
            } else {
                vec![P2Action::Unsubmit]
            }
        } else if state.restored_b {
            vec![]
        } else if state.default_a {
            vec![P2Action::Assign]
        } else {
            match state.named_path {
                None => vec![P2Action::Change],
                Some("a.txt") => vec![P2Action::Move],
                Some(_) if state.pending_delete_c => vec![P2Action::Revert],
                Some(_) => vec![P2Action::Remove, P2Action::Submit],
            }
        }
    }

    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
        let mut next = state.clone();
        next.last_action = Some(*action);
        match action {
            P2Action::Change => {
                next.work_a = Some(P2_EDIT);
                next.default_a = true;
            }
            P2Action::Assign => {
                next.default_a = false;
                next.named_path = Some("a.txt");
            }
            P2Action::Move => {
                next.named_path = Some("b.txt");
                next.work_b = next.work_a.take();
            }
            P2Action::Remove => next.pending_delete_c = true,
            P2Action::Revert => next.pending_delete_c = false,
            P2Action::Submit => {
                next.head_has_b = next.named_path.take() == Some("b.txt");
                if self.broken {
                    next.sibling_pending = false;
                }
            }
            P2Action::RevertSibling => next.sibling_pending = false,
            P2Action::Unsubmit => {
                next.head_has_b = false;
                next.restored_b = next.work_b.is_some();
            }
        }
        next
    }

    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
        let failure = match state.last_action {
            Some(P2Action::Change) if !state.default_a || state.work_a != Some(P2_EDIT) => {
                Some(("P2-L1", "edited file did not enter default"))
            }
            Some(P2Action::Assign)
                if state.default_a
                    || state.named_path != Some("a.txt")
                    || state.work_a != Some(P2_EDIT) =>
            {
                Some((
                    "P2-L2",
                    "assign did not transfer ownership and retain bytes",
                ))
            }
            Some(P2Action::Move)
                if state.default_a
                    || state.named_path != Some("b.txt")
                    || state.work_b != Some(P2_EDIT)
                    || state.work_a.is_some() =>
            {
                Some(("P2-L2", "move did not transfer ownership and retain bytes"))
            }
            Some(P2Action::Submit)
                if !state.sibling_pending || !state.head_has_b || state.named_path.is_some() =>
            {
                Some(("P2-L3", "submit did not isolate the target changelist"))
            }
            Some(P2Action::Unsubmit)
                if state.head_has_b || !state.restored_b || state.work_b != Some(P2_EDIT) =>
            {
                Some(("P2-L4", "unsubmit did not reconstruct pending work"))
            }
            _ => None,
        };
        failure
            .into_iter()
            .map(|(law, detail)| violation(law, detail, step_index))
            .collect()
    }
}

#[test]
fn p2_spec_bfs_and_calibration() -> TestResult {
    let laws = p2_laws();
    assert_eq!(laws.len(), 4);
    let valid = P2StateMachine { broken: false };
    let report = explore_bfs(&valid, 128, 10).map_err(|counterexample| {
        std::io::Error::other(format!("P2 BFS violation: {:?}", counterexample.violation))
    })?;
    assert!(report.visited_states >= 7 && report.max_depth_reached >= 6);
    assert_calibration_fails("p2-broken-submit", "P2-L3", || {
        let broken = P2StateMachine { broken: true };
        match explore_bfs(&broken, 128, 10) {
            Err(counterexample) => {
                assert_eq!(
                    counterexample.trace,
                    [
                        P2Action::Change,
                        P2Action::Assign,
                        P2Action::Move,
                        P2Action::Submit
                    ],
                );
                Err(counterexample.violation)
            }
            Ok(_) => Ok(()),
        }
    });
    Ok(())
}

#[derive(Clone, Debug)]
struct P2Observed {
    code: i32,
    stdout: String,
    stderr: String,
    status: Value,
    pending: Option<PendingState>,
    work_a: Option<String>,
    work_b: Option<String>,
    work_c: Option<String>,
    work_d: Option<String>,
    head_id: String,
}

struct P2OracleDriver {
    fixture: GoldenFixture,
    initial_head: String,
    tracker: RefCell<ReachabilityTracker>,
}

impl P2OracleDriver {
    fn new() -> TestResult<Self> {
        let fixture = GoldenFixture::new(&[
            ("a.txt", "a baseline\n"),
            ("c.txt", "c baseline\n"),
            ("d.txt", "d baseline\n"),
        ])?;
        fixture.sd_json(&["init"])?;
        fixture.write("d.txt", "sibling edit\n")?;
        fixture.sd_json(&["change", "sibling"])?;
        fixture.sd_json(&["assign", "-c", "sibling", "d.txt"])?;
        Ok(Self {
            initial_head: fixture.head_id()?,
            fixture,
            tracker: RefCell::new(ReachabilityTracker::new()),
        })
    }
}

impl OracleDriver for P2OracleDriver {
    type ModelState = P2State;
    type Action = P2Action;
    type Observed = P2Observed;

    fn reset(&mut self) {}

    fn apply_model(&mut self, state: &mut Self::ModelState, action: &Self::Action) {
        *state = P2StateMachine { broken: false }.step(state, action);
    }

    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
        let (code, stdout, stderr) = match action {
            P2Action::Change => {
                self.fixture.write("a.txt", P2_EDIT).expect("P2 named edit");
                self.fixture.sd_raw(&["change", "named"])
            }
            P2Action::Assign => self.fixture.sd_raw(&["assign", "-c", "named", "a.txt"]),
            P2Action::Move => self
                .fixture
                .sd_raw(&["move", "-c", "named", "a.txt", "b.txt"]),
            P2Action::Remove => self.fixture.sd_raw(&["remove", "-c", "named", "c.txt"]),
            P2Action::Revert => self.fixture.sd_raw(&["revert", "-c", "named", "c.txt"]),
            P2Action::Submit => {
                self.fixture
                    .sd_raw(&["submit", "-c", "named", "-d", "P2 named submit"])
            }
            P2Action::RevertSibling => self.fixture.sd_raw(&["revert", "-c", "sibling", "d.txt"]),
            P2Action::Unsubmit => self.fixture.sd_raw(&["unsubmit"]),
        };
        let pending =
            (code == 0 && matches!(action, P2Action::Submit | P2Action::Unsubmit)).then(|| {
                let path = WorkspacePaths::from_repo_root(&self.fixture.root).pending_path("main");
                let bytes = fs::read(path).expect("P2 persisted pending state");
                serde_json::from_slice(&bytes).expect("P2 pending JSON")
            });
        P2Observed {
            code,
            stdout,
            stderr,
            status: if code == 0 {
                self.fixture.sd_json(&["status"]).expect("P2 status")
            } else {
                Value::Null
            },
            pending,
            work_a: self.fixture.read("a.txt").ok(),
            work_b: self.fixture.read("b.txt").ok(),
            work_c: self.fixture.read("c.txt").ok(),
            work_d: self.fixture.read("d.txt").ok(),
            head_id: self.fixture.head_id().expect("P2 HEAD"),
        }
    }

    fn check_step(
        &self,
        model: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation> {
        let action = model.last_action.expect("P2 model action");
        let law = match action {
            P2Action::Change => "P2-L1",
            P2Action::Assign | P2Action::Move | P2Action::Remove | P2Action::Revert => "P2-L2",
            P2Action::Submit | P2Action::RevertSibling => "P2-L3",
            P2Action::Unsubmit => "P2-L4",
        };
        require(observed.code == 0, law, || {
            format!(
                "{action:?} failed: stdout={} stderr={}",
                observed.stdout, observed.stderr
            )
        })?;
        let files = observed.status["files"]
            .as_array()
            .ok_or_else(|| violation(law, "status did not report files", 0))?;
        let in_cl = |path, cl| {
            files
                .iter()
                .any(|file| file["path"] == path && file["cl"] == cl)
        };
        let expected_c = (!model.pending_delete_c).then_some("c baseline\n");
        let expected_d = if model.sibling_pending {
            "sibling edit\n"
        } else {
            "d baseline\n"
        };
        require(
            observed.work_a.as_deref() == model.work_a
                && observed.work_b.as_deref() == model.work_b
                && observed.work_c.as_deref() == expected_c
                && observed.work_d.as_deref() == Some(expected_d)
                && in_cl("d.txt", "sibling") == model.sibling_pending
                && (observed.head_id != self.initial_head) == model.head_has_b,
            law,
            || format!("{action:?} diverged: model={model:?}, observed={observed:?}"),
        )?;
        match action {
            P2Action::Change => {
                require(in_cl("a.txt", "default"), law, || {
                    format!("default missing edited file: {files:?}")
                })?;
            }
            P2Action::Assign | P2Action::Move => {
                let target = model.named_path.expect("P2 assigned or moved path");
                require(
                    in_cl(target, "named")
                        && !in_cl("a.txt", "default")
                        && !in_cl("b.txt", "default"),
                    law,
                    || format!("wrong ownership after {action:?}: {files:?}"),
                )?;
            }
            P2Action::Remove | P2Action::Revert => {
                require(
                    in_cl("c.txt", "named") == model.pending_delete_c,
                    law,
                    || format!("wrong pending delete state: {files:?}"),
                )?;
                return Ok(());
            }
            P2Action::Submit => {
                let repository = Repository::open(&self.fixture.root).expect("P2 repository");
                let head = repository
                    .head()
                    .and_then(|head| head.peel_to_commit())
                    .expect("P2 commit");
                let tree = head.tree().expect("P2 tree");
                let blob = |path| {
                    tree.get_name(path)
                        .and_then(|entry| repository.find_blob(entry.id()).ok())
                };
                let pending = observed
                    .pending
                    .as_ref()
                    .expect("P2 submitted pending state");
                require(
                    head.parent_count() == 1
                        && head.parent_id(0).expect("P2 parent").to_string() == self.initial_head
                        && tree.len() == 3
                        && blob("a.txt").is_none()
                        && blob("b.txt").is_some_and(|blob| blob.content() == P2_EDIT.as_bytes())
                        && blob("c.txt").is_some_and(|blob| blob.content() == b"c baseline\n")
                        && blob("d.txt").is_some_and(|blob| blob.content() == b"d baseline\n")
                        && !pending.changelists.contains_key("named")
                        && pending.changelists.get("sibling").is_some_and(|cl| {
                            cl.files.len() == 1 && cl.files[0].depot_path == "//depot/d.txt"
                        }),
                    law,
                    || {
                        format!(
                            "submit changed more than the target or cleared sibling: {observed:?}"
                        )
                    },
                )?;
            }
            P2Action::RevertSibling => return Ok(()),
            P2Action::Unsubmit => {
                let pending = observed
                    .pending
                    .as_ref()
                    .expect("P2 unsubmitted pending state");
                require(
                    model.restored_b
                        && pending.changelists.iter().any(|(name, cl)| {
                            in_cl("b.txt", name.as_str())
                                && cl.files.len() == 2
                                && ["//depot/a.txt", "//depot/b.txt"]
                                    .into_iter()
                                    .all(|path| cl.files.iter().any(|file| file.depot_path == path))
                        }),
                    law,
                    || format!("unsubmit did not restore the submitted paths: {observed:?}"),
                )?;
            }
        }
        self.tracker.borrow_mut().record_law(law);
        Ok(())
    }
}

#[test]
fn p2_oracle_write_trace() -> TestResult {
    let mut driver = P2OracleDriver::new()?;
    let actions = [
        P2Action::Change,
        P2Action::Assign,
        P2Action::Move,
        P2Action::Remove,
        P2Action::Revert,
        P2Action::Submit,
        P2Action::RevertSibling,
        P2Action::Unsubmit,
    ];
    run_history(&mut driver, P2State::new(), &actions).map_err(history_error)?;
    driver
        .tracker
        .borrow()
        .assert_all_reached(&["P2-L1", "P2-L2", "P2-L3", "P2-L4"])?;
    Ok(())
}

#[test]
fn p2_scoped_revert_and_remove_preserve_sibling_subtrees() -> TestResult {
    let fixture = GoldenFixture::new(&[
        ("dir/top.txt", "one\n"),
        ("dir/sub/deep.txt", "two\n"),
        ("rem/a.txt", "ra\n"),
        ("rem/sub/b.txt", "rb\n"),
        ("other/keep.txt", "keep\n"),
    ])?;
    fixture.sd_json(&["init"])?;
    fs::write(fixture.root.join("dir/top.txt"), "one\ndirty\n")?;
    fs::write(fixture.root.join("dir/sub/deep.txt"), "two\ndirty\n")?;
    fs::write(fixture.root.join("other/keep.txt"), "keep\ndirty\n")?;

    fixture.sd_json(&["revert", "./dir/*"])?;
    assert_eq!(
        fs::read_to_string(fixture.root.join("dir/top.txt"))?,
        "one\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("dir/sub/deep.txt"))?,
        "two\ndirty\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("other/keep.txt"))?,
        "keep\ndirty\n"
    );

    let removed = fixture.sd_json(&["remove", "./rem/*"])?;
    let removed_files: Vec<&str> = removed["files"]
        .as_array()
        .map(|items| items.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert_eq!(removed_files, vec!["rem/a.txt"]);
    assert!(!fixture.root.join("rem/a.txt").exists());
    assert!(fixture.root.join("rem/sub/b.txt").exists());
    Ok(())
}

/// Uses enough files to reach the parallel reconcile and snapshot paths.
#[test]
fn p2_bulk_submit_commits_every_action_and_undo_restores_it() -> TestResult {
    const FILES: usize = 60;
    let path = |index: usize| format!("dir{}/file{index:02}.txt", index % 5);
    let initial = (0..FILES)
        .map(|index| (path(index), format!("base {index}\n")))
        .collect::<Vec<_>>();
    let borrowed = initial
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let fixture = GoldenFixture::new(&borrowed)?;
    fixture.sd_json(&["init"])?;
    let base = fixture.head_id()?;

    // One third is edited, one third is deleted, and one third stays. New files are added.
    for index in 0..FILES {
        match index % 3 {
            0 => fixture.write(&path(index), &format!("edited {index}\n"))?,
            1 => fs::remove_file(fixture.root.join(path(index)))?,
            _ => {}
        }
        fixture.write(
            &format!("new/added{index:02}.txt"),
            &format!("added {index}\n"),
        )?;
    }
    let content = |index: usize| match index % 3 {
        0 => Some(format!("edited {index}\n")),
        1 => None,
        _ => Some(format!("base {index}\n")),
    };

    // A scoped submit takes only the named edits and leaves every other file open.
    let edits = (0..FILES).step_by(3).map(path).collect::<Vec<_>>();
    let mut args = vec!["submit", "-d", "bulk edits"];
    args.extend(edits.iter().map(String::as_str));
    fixture.sd_json(&args)?;
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(
        status["files"].as_array().map(Vec::len),
        Some(FILES / 3 + FILES),
        "{status}"
    );
    let scoped = fixture.head_id()?;
    assert_ne!(scoped, base);

    fixture.sd_json(&["submit", "-d", "bulk adds and deletes"])?;
    let head_content = |relative: &str| -> TestResult<Option<String>> {
        let repository = Repository::open(&fixture.root)?;
        let tree = repository.head()?.peel_to_tree()?;
        let Ok(entry) = tree.get_path(Path::new(relative)) else {
            return Ok(None);
        };
        let blob = repository.find_blob(entry.id())?;
        Ok(Some(String::from_utf8(blob.content().to_vec())?))
    };
    for index in 0..FILES {
        assert_eq!(head_content(&path(index))?, content(index));
        assert_eq!(
            head_content(&format!("new/added{index:02}.txt"))?,
            Some(format!("added {index}\n"))
        );
    }

    let undoable = fixture.sd_json(&["journal", "undoable"])?;
    let event_id = undoable["operations"][0]["eventId"]
        .as_str()
        .ok_or("submit event id")?;
    fixture.sd_json(&["undo", event_id])?;
    assert_eq!(fixture.head_id()?, scoped);
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(
        status["files"].as_array().map(Vec::len),
        Some(FILES / 3 + FILES),
        "{status}"
    );
    for index in 0..FILES {
        assert_eq!(fixture.read(&path(index)).ok(), content(index));
        assert_eq!(
            fixture.read(&format!("new/added{index:02}.txt"))?,
            format!("added {index}\n")
        );
    }
    Ok(())
}

/// `rename_status` unit tests cover more files than libgit2 can pair.
#[test]
fn p2_large_move_stays_one_change_through_assign_submit_and_revert() -> TestResult {
    const FILES: usize = 60;
    let initial = (0..FILES)
        .map(|index| {
            (
                format!("old/f{index:04}.txt"),
                format!("content of {index}\n"),
            )
        })
        .collect::<Vec<_>>();
    let borrowed = initial
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let fixture = GoldenFixture::new(&borrowed)?;
    fixture.sd_json(&["init"])?;
    let moved = |status: &serde_json::Value| {
        status["files"].as_array().is_some_and(|files| {
            files.len() == FILES
                && files.iter().all(|file| {
                    let (Some(path), Some(old)) = (file["path"].as_str(), file["oldPath"].as_str())
                    else {
                        return false;
                    };
                    file["action"] == "move" && path.replacen("new/", "old/", 1) == old
                })
        })
    };

    // A move outside Soda is one set of moves, and assign takes both sides of each move.
    fs::rename(fixture.root.join("old"), fixture.root.join("new"))?;
    let status = fixture.sd_json(&["status"])?;
    assert!(moved(&status), "{}", status["summary"]);
    fixture.sd_json(&["assign", "-c", "bulk", "new/..."])?;
    fixture.sd_json(&["submit", "-c", "bulk", "-d", "move every file"])?;
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["summary"]["clean"], true, "{}", status["summary"]);
    assert!(!fixture.root.join("old/f0000.txt").exists());

    // A move by Soda of files that are already open keeps one record for each file.
    fixture.sd_json(&["move", "new", "next"])?;
    fixture.sd_json(&["move", "next", "last"])?;
    let status = fixture.sd_json(&["status"])?;
    let files = status["files"].as_array().ok_or("status files")?;
    assert_eq!(files.len(), FILES, "{}", status["summary"]);
    assert!(files.iter().all(|file| file["action"] == "move"
        && file["oldPath"]
            .as_str()
            .is_some_and(|old| old.starts_with("new/"))));
    fixture.sd_json(&["revert", "-a"])?;
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["summary"]["clean"], true, "{}", status["summary"]);
    for (path, content) in &initial {
        assert_eq!(fixture.read(&path.replacen("old/", "new/", 1))?, *content);
    }
    Ok(())
}

/// The fixture has no remote, so a real update would fail at the sync.
#[test]
fn p1_update_preview_changes_nothing_and_returns_the_performance_report() -> TestResult {
    let fixture = GoldenFixture::new(&[(
        "Cargo.toml",
        "[package]\nname = \"soda-rs\"\nversion = \"0.1.0\"\n",
    )])?;
    fixture.sd_json(&["init"])?;
    let root = fixture.root.to_string_lossy().into_owned();
    fixture.sd_json(&["config", "set", "-p", "update.sourceRoot", &root])?;
    let head = fixture.head_id()?;
    for args in [
        &["update", "-n"][..],
        &["update", "-n", "-z"],
        &["-z", "update", "-n"],
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_sd"))
            .arg("-g")
            .arg(format!("profile.home={}", fixture.home.display()))
            .args(args)
            .current_dir(&fixture.root)
            .output()?;
        let envelope: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(envelope["ok"], true, "{args:?}: {envelope}");
        let data = &envelope["data"];
        assert_eq!(data["dryRun"], true, "{envelope}");
        for field in ["current", "synced", "built", "installed"] {
            assert_eq!(data[field], false, "{field}: {envelope}");
        }
        assert_eq!(
            fs::canonicalize(data["repoRoot"].as_str().ok_or("repoRoot")?)?,
            fs::canonicalize(&fixture.root)?
        );
        let report = &envelope["performance"];
        if args.contains(&"-z") {
            assert_eq!(report["command"], "update", "{envelope}");
            for name in ["update:find-checkout", "update:check-binary"] {
                assert!(
                    report["phases"]
                        .as_array()
                        .is_some_and(|phases| phases.iter().any(|phase| phase["name"] == name)),
                    "missing {name}: {report}"
                );
            }
        } else {
            assert!(report.is_null(), "{envelope}");
        }
    }
    assert_eq!(fixture.head_id()?, head);
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);
    Ok(())
}

/// An interactive session leaves standard output empty, so `-z` returns a JSON result.
#[test]
fn p3_interactive_review_returns_the_performance_report_as_json() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    let session = |args: &[&str], stderr: &str, exit_code: u8| {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        soda_rs::render_captured_at(&fixture.root, &args, |_| soda_rs::CliOutput {
            stdout: String::new(),
            stderr: stderr.to_owned(),
            exit_code,
        })
    };

    let output = session(&["tdiff", "-z"], "", 0);
    let envelope: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(envelope["ok"], true, "{envelope}");
    assert_eq!(envelope["command"], "tdiff", "{envelope}");
    assert_eq!(envelope["performance"]["command"], "tdiff", "{envelope}");
    assert_eq!(output.stderr, "");

    let output = session(&["tdiff", "-z"], "soda: session failed\n", 1);
    let envelope: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(envelope["ok"], false, "{envelope}");
    assert_eq!(envelope["error"], "soda: session failed", "{envelope}");
    assert_eq!(envelope["performance"]["exitCode"], 1, "{envelope}");
    assert_eq!(output.stderr, "");
    assert!(!fixture.root.join(".sd/perf").exists());

    // Without the switch, the session result does not change.
    let output = session(&["tdiff"], "soda: session failed\n", 1);
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, "soda: session failed\n");
    Ok(())
}

/// The executable runs the review commands itself, so this test starts the executable.
#[test]
fn p3_review_commands_accept_the_capture_switch() -> TestResult {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let fixture = GoldenFixture::new(&[("tracked.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "changed\n")?;
    let run = |args: &[&str], input: &str| -> TestResult<(String, String)> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
            .arg("-g")
            .arg(format!("profile.home={}", fixture.home.display()))
            .args(args)
            .current_dir(&fixture.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("child stdin")?
            .write_all(input.as_bytes())?;
        let output = child.wait_with_output()?;
        Ok((
            String::from_utf8(output.stdout)?,
            String::from_utf8(output.stderr)?,
        ))
    };
    let (diff, _) = run(&["diff"], "")?;

    // The JSON result holds the text beside the report, and no file is written.
    for (plain, captured) in [
        (&["tdiff"][..], [&["-z", "tdiff"][..], &["tdiff", "-z"]]),
        (
            &["tdiff", "-i"],
            [&["-z", "tdiff", "-i"], &["tdiff", "-i", "-z"]],
        ),
    ] {
        let (expected, _) = run(plain, &diff)?;
        assert!(expected.contains("tracked.txt"), "{expected}");
        for args in captured {
            let (stdout, stderr) = run(args, &diff)?;
            let envelope: Value = serde_json::from_str(&stdout)?;
            assert_eq!(envelope["data"]["text"], expected, "{args:?}: {stderr}");
            assert_eq!(envelope["performance"]["command"], "tdiff", "{envelope}");
            assert_eq!(stderr, "", "{args:?}");
        }
    }

    // Invalid input stops before a viewer opens. The error proves that the input was read.
    for args in [["-z", "vdiff", "-i"], ["vdiff", "-i", "-z"]] {
        let (stdout, stderr) = run(&args, "not JSON")?;
        let envelope: serde_json::Value = serde_json::from_str(&stdout)?;
        assert!(
            envelope["error"]
                .as_str()
                .is_some_and(|error| error.contains("cannot parse sd diff JSON from stdin")),
            "{args:?}: {envelope}{stderr}"
        );
        assert_eq!(envelope["performance"]["command"], "vdiff", "{envelope}");
    }
    assert!(!fixture.root.join(".sd/perf").exists());
    Ok(())
}

fn p3_laws() -> Vec<Law> {
    laws_for(
        "P3",
        &[
            (
                "P3-L1",
                "Diff and history never mutate worktree or .sd.",
                "golden_paths P3; diff/history",
                &["initialized seeded repo"],
            ),
            (
                "P3-L2",
                "Describe and files never mutate worktree or .sd.",
                "golden_paths P3; describe/files",
                &["tracked file at HEAD"],
            ),
            (
                "P3-L3",
                "Print never materializes or rewrites worktree or .sd state.",
                "golden_paths P3; print",
                &["HEAD-only output"],
            ),
            (
                "P3-L4",
                "Filelog, annotate, and chunks are read-only inspection.",
                "golden_paths P3; filelog/annotate/chunks",
                &["tracked text file"],
            ),
        ],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum P3Action {
    Diff,
    DiffStat,
    DiffPatch,
    History,
    Describe,
    Files,
    Print,
    Filelog,
    Annotate,
    Chunks,
}

impl P3Action {
    const ALL: [Self; 10] = [
        Self::Diff,
        Self::DiffStat,
        Self::DiffPatch,
        Self::History,
        Self::Describe,
        Self::Files,
        Self::Print,
        Self::Filelog,
        Self::Annotate,
        Self::Chunks,
    ];

    fn bit(self) -> u16 {
        1 << (self as u16)
    }

    fn law(self) -> &'static str {
        match self {
            Self::Diff | Self::DiffStat | Self::DiffPatch | Self::History => "P3-L1",
            Self::Describe | Self::Files => "P3-L2",
            Self::Print => "P3-L3",
            Self::Filelog | Self::Annotate | Self::Chunks => "P3-L4",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct P3State {
    readonly_cmds: u16,
    worktree_writes: u16,
    sd_state_writes: u16,
}

struct P3StateMachine {
    broken: bool,
}

impl StateMachine for P3StateMachine {
    type State = P3State;
    type Action = P3Action;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![P3State::default()]
    }

    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
        P3Action::ALL
            .into_iter()
            .filter(|action| state.readonly_cmds & action.bit() == 0)
            .collect()
    }

    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
        let mut next = state.clone();
        next.readonly_cmds |= action.bit();
        if self.broken
            && matches!(
                action,
                P3Action::Diff | P3Action::DiffStat | P3Action::DiffPatch
            )
        {
            next.worktree_writes |= action.bit();
            next.sd_state_writes |= action.bit();
        }
        next
    }

    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
        let writes = state.worktree_writes | state.sd_state_writes;
        P3Action::ALL
            .into_iter()
            .filter(|action| writes & action.bit() != 0)
            .map(|action| {
                violation(
                    action.law(),
                    format!("{action:?} mutated inspection state"),
                    step_index,
                )
            })
            .collect()
    }
}

#[test]
fn p3_spec_bfs_and_calibration() -> TestResult {
    let laws = p3_laws();
    assert_eq!(laws.len(), 4);
    let valid = P3StateMachine { broken: false };
    let report = explore_bfs(&valid, 2048, 10).map_err(|counterexample| {
        std::io::Error::other(format!("P3 BFS violation: {:?}", counterexample.violation))
    })?;
    assert_eq!(report.visited_states, 1 << P3Action::ALL.len());
    assert_eq!(report.max_depth_reached, P3Action::ALL.len());
    assert_calibration_fails("p3-broken-readonly", "P3-L1", || {
        let broken = P3StateMachine { broken: true };
        match explore_bfs(&broken, 2048, 10) {
            Err(counterexample) => {
                assert_eq!(counterexample.trace, [P3Action::Diff]);
                Err(counterexample.violation)
            }
            Ok(_) => Ok(()),
        }
    });
    Ok(())
}

#[test]
fn p3_sidequest_oracle_isolates_equal_tips_and_pending_images() -> TestResult {
    let fixture = GoldenFixture::new(&[("shared.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    let started = fixture.sd_json(&["sidequest", "start", "payload", "-s", "off"])?;
    let child = Path::new(started[0]["path"].as_str().ok_or("child path")?);
    fixture.write("shared.txt", "caller\n")?;
    fs::write(child.join("shared.txt"), "child\n")?;
    fs::write(child.join("new.txt"), "new\n")?;
    let before = snapshot_tree_digests(child)?;
    let rows = fixture.sd_json(&["diff", "-s", "payload", "-v", "full"])?;
    let files = rows
        .as_array()
        .ok_or("diff records")?
        .iter()
        .skip(1)
        .map(|row| (row["path"].as_str(), row["newContent"].as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        [
            (Some("new.txt"), Some("new\n")),
            (Some("shared.txt"), Some("child\n"))
        ]
    );
    assert_eq!(snapshot_tree_digests(child)?, before);
    assert_eq!(fixture.read("shared.txt")?, "caller\n");
    Ok(())
}

fn is_journal_segment(path: &Path) -> bool {
    path.parent() == Some(Path::new("journal"))
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.strip_suffix(".ndjson").is_some_and(|stem| {
                    stem.len() == 10 && stem.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
}

fn stable_meta(bytes: &[u8]) -> TestResult<serde_json::Map<String, Value>> {
    let mut fields: serde_json::Map<String, Value> = serde_json::from_slice(bytes)?;
    for field in [
        "version",
        "repoId",
        "repoPath",
        "originUrl",
        "firstCommitSha",
        "createdAt",
        "clonePrefix",
    ] {
        if !fields.contains_key(field) {
            return Err(format!("meta.json is missing {field}").into());
        }
    }
    fields.remove("lastUsed");
    Ok(fields)
}

struct P3Snapshot {
    root: TreeDigests,
    sd: TreeDigests,
    meta_bytes: Vec<u8>,
    journal: BTreeMap<PathBuf, Vec<u8>>,
}

impl P3Snapshot {
    fn capture(fixture: &GoldenFixture) -> TestResult<Self> {
        let paths = WorkspacePaths::from_repo_root(&fixture.root);
        let meta_bytes = fs::read(paths.meta_path())?;
        let sd = snapshot_tree_digests(paths.root())?;
        let journal = sd
            .keys()
            .filter(|path| is_journal_segment(path))
            .map(|path| Ok((path.clone(), fs::read(paths.root().join(path))?)))
            .collect::<Result<_, std::io::Error>>()?;
        Ok(Self {
            root: fixture.snapshot_root()?,
            sd,
            meta_bytes,
            journal,
        })
    }

    fn check_unchanged(&self, after: &Self, fixture: &GoldenFixture) -> TestResult {
        let before_meta = stable_meta(&self.meta_bytes)?;
        let after_meta = stable_meta(&after.meta_bytes)?;
        if before_meta != after_meta {
            return Err(format!(
                "meta.json changed outside lastUsed: before={before_meta:?}, after={after_meta:?}"
            )
            .into());
        }
        for (path, bytes) in &self.journal {
            if !after
                .journal
                .get(path)
                .is_some_and(|after| after.starts_with(bytes))
            {
                return Err(format!(
                    "journal segment was deleted or rewritten: {}",
                    path.display()
                )
                .into());
            }
        }
        let work_events = fixture.worktree_events(&self.root, &after.root);
        let sd_events: Vec<_> = diff_tree_digests(&self.sd, &after.sd)
            .into_iter()
            .filter(|event| {
                !(is_journal_segment(Path::new(event_path(event)))
                    || matches!(event, WriteEvent::Modified(path) if path == "meta.json"))
            })
            .collect();
        if !work_events.is_empty() || !sd_events.is_empty() {
            return Err(format!(
                "inspection wrote the worktree or .sd: work={work_events:?}, sd={sd_events:?}"
            )
            .into());
        }
        Ok(())
    }
}

struct P3Observed {
    code: i32,
    stdout: String,
    stderr: String,
    before: TestResult<P3Snapshot>,
    after: TestResult<P3Snapshot>,
}

struct P3OracleDriver {
    fixture: GoldenFixture,
    tracker: RefCell<ReachabilityTracker>,
}

impl P3OracleDriver {
    fn new() -> TestResult<Self> {
        let fixture = GoldenFixture::new(&[("tracked.txt", "one\ntwo\nthree\n")])?;
        fixture.sd_json(&["init"])?;
        fixture.write("tracked.txt", "one\ntwo modified\nthree\n")?;
        fixture.sd_json(&["opened"])?;
        Ok(Self {
            fixture,
            tracker: RefCell::new(ReachabilityTracker::new()),
        })
    }
}

impl OracleDriver for P3OracleDriver {
    type ModelState = P3Action;
    type Action = P3Action;
    type Observed = P3Observed;

    fn reset(&mut self) {}

    fn apply_model(&mut self, state: &mut Self::ModelState, action: &Self::Action) {
        *state = *action;
    }

    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
        let before = P3Snapshot::capture(&self.fixture);
        let args: &[&str] = match action {
            P3Action::Diff => &["diff"],
            P3Action::DiffStat => &["diff", "-v", "stat"],
            P3Action::DiffPatch => &["diff", "-v", "patch"],
            P3Action::History => &["history"],
            P3Action::Describe => &["describe", "HEAD"],
            P3Action::Files => &["files", "..."],
            P3Action::Print => &["print", "tracked.txt"],
            P3Action::Filelog => &["filelog", "tracked.txt"],
            P3Action::Annotate => &["annotate", "tracked.txt"],
            P3Action::Chunks => &["chunks", "tracked.txt"],
        };
        let (code, stdout, stderr) = self.fixture.sd_raw(args);
        P3Observed {
            code,
            stdout,
            stderr,
            before,
            after: P3Snapshot::capture(&self.fixture),
        }
    }

    fn check_step(
        &self,
        model: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation> {
        let law = model.law();
        require(observed.code == 0, law, || {
            format!(
                "{model:?} failed: stdout={} stderr={}",
                observed.stdout, observed.stderr
            )
        })?;
        if matches!(model, P3Action::DiffStat | P3Action::DiffPatch) {
            let response: Value = serde_json::from_str(&observed.stdout).map_err(|error| {
                violation(
                    law,
                    format!(
                        "{model:?} invalid JSON: {error}; stdout={}",
                        observed.stdout
                    ),
                    0,
                )
            })?;
            let data = response
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    violation(law, format!("{model:?} data must be a record array"), 0)
                })?;
            let file = data
                .iter()
                .find(|record| record.get("kind").and_then(Value::as_str) == Some("file"));
            require(file.is_some(), law, || {
                format!("{model:?} data must contain a kind=file record")
            })?;
            let file = file.expect("kind=file record checked above");
            require(file.get("oldContent").is_none(), law, || {
                format!("{model:?} file record must omit oldContent")
            })?;
            require(file.get("newContent").is_none(), law, || {
                format!("{model:?} file record must omit newContent")
            })?;
            match model {
                P3Action::DiffStat => {
                    require(file.get("diff").is_none(), law, || {
                        format!("{model:?} stat file record must omit diff")
                    })?;
                    require(file.get("format").is_none(), law, || {
                        format!("{model:?} stat file record must omit format")
                    })?;
                }
                P3Action::DiffPatch => {
                    require(file.get("diff").is_some(), law, || {
                        format!("{model:?} patch file record must contain diff")
                    })?;
                    require(file.get("format").is_some(), law, || {
                        format!("{model:?} patch file record must contain format")
                    })?;
                }
                _ => unreachable!("diff projection match guard"),
            }
        }
        let (before, after) = match (&observed.before, &observed.after) {
            (Ok(before), Ok(after)) => (before, after),
            (Err(error), _) => {
                return Err(violation(
                    law,
                    format!("snapshot before {model:?}: {error}"),
                    0,
                ))
            }
            (_, Err(error)) => {
                return Err(violation(
                    law,
                    format!("snapshot after {model:?}: {error}"),
                    0,
                ))
            }
        };
        before
            .check_unchanged(after, &self.fixture)
            .map_err(|error| violation(law, format!("{model:?}: {error}"), 0))?;
        self.tracker.borrow_mut().record_law(law);
        Ok(())
    }
}

#[test]
fn p3_oracle_write_trace() -> TestResult {
    let mut driver = P3OracleDriver::new()?;
    let before = P3Snapshot::capture(&driver.fixture)?;
    run_history(&mut driver, P3Action::Diff, &P3Action::ALL).map_err(history_error)?;
    before.check_unchanged(&P3Snapshot::capture(&driver.fixture)?, &driver.fixture)?;
    driver
        .tracker
        .borrow()
        .assert_all_reached(&["P3-L1", "P3-L2", "P3-L3", "P3-L4"])?;
    Ok(())
}

#[test]
fn p3_diff_path_preserves_split_chunk_ownership_and_readonly_snapshot() -> TestResult {
    // WHY: Guards P3 drift alignment for `src/inspect/diff.rs` split-ownership path diffs and
    // compact record parity (CI run 48703599415 caught P3 drift lock on commit 3e8e3473).
    let fixture = GoldenFixture::new(&[("tracked.txt", "one\ntwo\nthree\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "one changed\ntwo\nthree changed\n")?;
    fixture.sd_json(&["status"])?;
    fixture.sd_json(&["change", "named"])?;
    fixture.sd_json(&["chunk", "-c", "named", "tracked.txt:3-3"])?;

    let before = P3Snapshot::capture(&fixture)?;
    let full = fixture.sd_json(&["diff", "tracked.txt"])?;
    let stat = fixture.sd_json(&["diff", "-v", "stat", "tracked.txt"])?;
    let patch = fixture.sd_json(&["diff", "-v", "patch", "tracked.txt"])?;
    before.check_unchanged(&P3Snapshot::capture(&fixture)?, &fixture)?;

    fn chunk_owners(records: &Value) -> Vec<&str> {
        let mut owners: Vec<_> = records
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["kind"] == "chunk")
            .filter_map(|record| record["cl"].as_str())
            .collect();
        owners.sort_unstable();
        owners
    }
    assert_eq!(chunk_owners(&full), vec!["default", "named"]);
    assert_eq!(chunk_owners(&stat), vec!["default", "named"]);
    assert_eq!(chunk_owners(&patch), vec!["default", "named"]);

    fn file_record(records: &Value) -> &Value {
        records
            .as_array()
            .expect("diff data array")
            .iter()
            .find(|record| record["kind"] == "file")
            .expect("kind=file record")
    }
    let stat_file = file_record(&stat);
    let patch_file = file_record(&patch);
    for omitted in ["oldContent", "newContent", "orig", "changed", "context"] {
        assert!(stat_file.get(omitted).is_none());
        assert!(patch_file.get(omitted).is_none());
    }
    assert!(stat_file.get("diff").is_none());
    assert!(stat_file.get("format").is_none());
    assert!(patch_file.get("diff").is_some());
    assert!(patch_file.get("format").is_some());
    for shared in [
        "path",
        "action",
        "oldPath",
        "newPath",
        "type",
        "additions",
        "deletions",
        "cl",
    ] {
        assert_eq!(stat_file[shared], patch_file[shared]);
    }
    assert_eq!(stat_file["cl"], "named");
    let glob_stat = fixture.sd_json(&["diff", "-v", "stat", "./*"])?;
    assert_eq!(file_record(&glob_stat)["path"], stat_file["path"]);
    let ellipsis_stat = fixture.sd_json(&["diff", "-v", "stat", "./..."])?;
    assert_eq!(file_record(&ellipsis_stat)["path"], stat_file["path"]);
    Ok(())
}

/// A wrong path must not connect the repository that contains it.
#[test]
fn p1_connect_uses_only_the_repository_at_an_explicit_path() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "one\n")])?;
    let child = fixture.root.join("child");
    git2::Repository::init(&child)?;
    fs::create_dir(fixture.root.join("plain"))?;
    let source = "https://example.invalid/team/repository.git";
    let origin = |root: &Path| -> TestResult<Option<String>> {
        let repository = git2::Repository::open(root)?;
        let remote = repository.find_remote("origin").ok();
        Ok(remote.and_then(|remote| remote.url().ok().map(str::to_owned)))
    };
    let parent_origin = origin(&fixture.root)?;

    for path in ["plain", "missing"] {
        let (code, stdout, _) = fixture.sd_raw(&["connect", source, path]);
        assert_ne!(code, 0, "{path}: {stdout}");
        assert_eq!(origin(&fixture.root)?, parent_origin, "{path}");
    }
    fixture.sd_json(&["connect", source, "child"])?;
    assert_eq!(origin(&child)?.as_deref(), Some(source));
    assert_eq!(origin(&fixture.root)?, parent_origin);
    Ok(())
}

/// Git lists an untracked nested repository as one directory entry. It is not a file to open.
fn write_nested_repositories(fixture: &GoldenFixture) -> TestResult {
    for path in ["nested", "plain/inner", "ignored/deep"] {
        git2::Repository::init(fixture.root.join(path))?;
        fixture.write(&format!("{path}/own.txt"), "own\n")?;
    }
    fixture.write(".gitignore", "ignored/\n")?;
    fixture.write("plain/loose.txt", "loose\n")
}

#[test]
fn p1_clean_keeps_nested_repositories() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "one\n")])?;
    fixture.sd_json(&["init"])?;
    write_nested_repositories(&fixture)?;
    fixture.write("ignored/loose.txt", "loose\n")?;

    fixture.sd_json(&["clean"])?;
    assert!(!fixture.root.join("plain/loose.txt").exists());
    assert!(fixture.root.join("ignored/loose.txt").exists());
    fixture.write(".gitignore", "ignored/\n")?;
    fixture.sd_json(&["clean", "-x"])?;
    assert!(!fixture.root.join("ignored/loose.txt").exists());
    for path in ["nested", "plain/inner", "ignored/deep"] {
        let root = fixture.root.join(path);
        assert_eq!(fs::read_to_string(root.join("own.txt"))?, "own\n");
        git2::Repository::open(&root)?;
    }
    Ok(())
}

#[test]
fn p2_nested_repositories_do_not_stop_work_on_other_files() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "one\n")])?;
    fixture.sd_json(&["init"])?;
    write_nested_repositories(&fixture)?;
    fixture.write("tracked.txt", "two\n")?;
    let expected = [".gitignore", "plain/loose.txt", "tracked.txt"];
    let paths = |records: &Value| -> Vec<String> {
        let mut paths = records
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|record| record["path"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        paths
    };

    let status = fixture.sd_json(&["status"])?;
    assert_eq!(paths(&status["files"]), expected);
    let diagnostics = status["diagnostics"].to_string();
    for path in ["nested/", "plain/inner/"] {
        assert!(
            diagnostics.contains(&format!("{path} is a separate Git repository")),
            "{diagnostics}"
        );
    }
    let opened = fixture.sd_json(&["opened"])?;
    assert_eq!(paths(&opened["changelists"][0]["files"]), expected);
    assert_eq!(paths(&fixture.sd_json(&["diff"])?), expected);
    let (code, stdout, stderr) = fixture.sd_raw(&["tdiff"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stdout.contains("nested"), "{stdout}");
    let pack = fixture.home.join("nested.dpk");
    let pack = pack.to_str().ok_or("pack path is not UTF-8")?;
    fixture.sd_json(&["pack", "default", "-o", pack])?;
    fixture.sd_json(&["materialize", "tracked.txt", "-c", "default"])?;
    fixture.sd_json(&["change", "all"])?;
    fixture.sd_json(&["assign", "-c", "all", "."])?;
    let (code, stdout, _) = fixture.sd_raw(&["assign", "-c", "all", "plain/inner/own.txt"]);
    assert_ne!(code, 0, "{stdout}");
    assert!(
        stdout.contains("plain/inner/ is a separate Git repository"),
        "{stdout}"
    );
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(paths(&status["files"]), expected);
    fixture.sd_json(&["submit", "-c", "all", "-d", "work"])?;

    let status = fixture.sd_json(&["status"])?;
    assert_eq!(paths(&status["files"]), Vec::<String>::new());
    let repository = git2::Repository::open(&fixture.root)?;
    let tree = repository.head()?.peel_to_tree()?;
    assert!(tree.get_path(Path::new("plain/loose.txt")).is_ok());
    assert!(tree.get_name("nested").is_none());
    assert!(tree.get_path(Path::new("plain/inner")).is_err());

    fixture.write("tracked.txt", "three\n")?;
    fixture.sd_json(&["shelf", "save"])?;
    assert_eq!(fixture.read("tracked.txt")?, "two\n");
    assert!(fixture.root.join("nested/own.txt").is_file());
    Ok(())
}

/// The help and the sidequest receipts tell the user to run `sd diff -s <name>`.
#[test]
fn p3_diff_stream_shows_committed_work_from_base_to_tip() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "one\n"), ("same.txt", "same\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.sd_json(&["stream", "create", "topic"])?;
    for (path, text) in [("tracked.txt", "two\n"), ("added.txt", "new\n")] {
        fixture.write(path, text)?;
        fixture.sd_json(&["status"])?;
        fixture.sd_json(&["submit", "-d", path])?;
    }
    fixture.write("same.txt", "pending\n")?;
    fixture.sd_json(&["status"])?;

    let paths = |records: &Value| -> Vec<String> {
        records
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["kind"] == "file")
            .filter_map(|record| record["path"].as_str().map(str::to_owned))
            .collect()
    };
    let before = P3Snapshot::capture(&fixture)?;
    let named = fixture.sd_json(&["diff", "-s", "topic"])?;
    assert_eq!(paths(&named), ["added.txt", "tracked.txt"]);
    assert_eq!(named[0]["previewKind"], "stream");
    assert_eq!(named[0]["previewStream"], "topic");
    // File records carry the render time, so compare the range and the paths.
    let current = fixture.sd_json(&["diff", "-s", "."])?;
    assert_eq!(current[0], named[0]);
    assert_eq!(paths(&current), paths(&named));
    let narrowed = fixture.sd_json(&["diff", "-s", "topic", "-v", "stat", "--", "tracked.txt"])?;
    assert_eq!(paths(&narrowed), ["tracked.txt"]);
    for (args, reason) in [
        (&["diff", "-s", "absent"][..], "unknown stream absent"),
        (&["diff", "-s", "default"], "stream default has no upstream"),
        (&["diff", "-s"], "requires a stream name"),
        (
            &["diff", "-s", "topic", "-c", "default"],
            "cannot be combined",
        ),
        (
            &["diff", "-s", "topic", "-p", "x.dpk"],
            "cannot be combined",
        ),
        (&["diff", "-s", "topic", "-r", "HEAD"], "cannot be combined"),
    ] {
        let (code, stdout, stderr) = fixture.sd_raw(args);
        assert_eq!(code, 1, "{args:?}: {stdout}");
        assert!(stdout.contains(reason), "{args:?}: {stdout} {stderr}");
    }
    before.check_unchanged(&P3Snapshot::capture(&fixture)?, &fixture)?;
    Ok(())
}

#[test]
fn p3_live_watch_tracks_pending_ownership_metadata() {
    use soda_rs::review_live_watch::{
        classify_native_live_watch_path, is_pending_metadata_path, NativeLiveWatchContext,
        NativeLiveWatchKind,
    };

    let repo_root = Path::new("p3-checkout");
    let pending_path = Path::new("external-sd")
        .join("worktrees")
        .join("wt-review")
        .join("pending.json");
    let atomic_temp = Path::new("external-sd")
        .join("worktrees")
        .join("wt-review")
        .join("pending.json.tmp.100.0");
    let other_wt = Path::new("external-sd")
        .join("worktrees")
        .join("wt-other")
        .join("pending.json");

    let context = NativeLiveWatchContext {
        repo_root,
        git_dir: None,
        common_git_dir: None,
        pending_path: Some(&pending_path),
        command_path: None,
    };
    assert!(is_pending_metadata_path(&pending_path, &pending_path));
    assert!(is_pending_metadata_path(&atomic_temp, &pending_path));
    assert!(!is_pending_metadata_path(&other_wt, &pending_path));
    assert_eq!(
        classify_native_live_watch_path(&pending_path, &context),
        NativeLiveWatchKind::Refresh
    );
    assert_eq!(
        classify_native_live_watch_path(&atomic_temp, &context),
        NativeLiveWatchKind::Refresh
    );
    assert_eq!(
        classify_native_live_watch_path(&other_wt, &context),
        NativeLiveWatchKind::Ignore
    );
}

#[test]
fn p3_shared_tdiff_and_vdiff_projection_produces_identical_text_files() -> TestResult {
    use soda_rs::review_native_session::{project_live_files, NativeReviewSession};
    use soda_rs::review_tdiff_interactive::TdiffApp;

    let fixture = GoldenFixture::new(&[("src/shared.rs", "pub fn val() -> i32 { 1 }\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("src/shared.rs", "pub fn val() -> i32 { 2 }\n")?;

    let mut session =
        NativeReviewSession::open_live(&fixture.root, &[]).map_err(|error| error.to_string())?;
    session
        .prepare_initial_presentation()
        .map_err(|error| error.to_string())?;
    let (vdiff_files, vdiff_selected, vdiff_ids) = project_live_files(&mut session)?;

    let tdiff_app = TdiffApp::open(&[], &fixture.root, None)?;
    assert_eq!(tdiff_app.selected_index(), vdiff_selected);
    assert_eq!(tdiff_app.file_identities(), vdiff_ids.as_slice());
    assert_eq!(tdiff_app.files().len(), vdiff_files.len());
    assert_eq!(
        tdiff_app.files()[vdiff_selected].rows,
        vdiff_files[vdiff_selected].rows
    );
    Ok(())
}

#[test]
fn p3_files_push_preview_preserves_split_owners() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "one\ntwo\nthree\n")])?;
    let origin = fixture.base.join("origin.git");
    Repository::init_bare(&origin)?;
    Repository::open(&fixture.root)?.remote("origin", origin.to_str().ok_or("origin path")?)?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "first\ntwo\nlast\n")?;
    fixture.sd_json(&["status"])?;
    fixture.sd_json(&["change", "named"])?;
    fixture.sd_json(&["chunk", "-c", "named", "tracked.txt:3-3"])?;

    fixture.sd_json(&["stream", "bind", "origin/main"])?;
    fixture.write("paths.txt", "tracked.txt\n")?;
    fixture.write("unrelated.txt", "pending\n")?;
    fixture.sd_json(&["assign", "-c", "named", "unrelated.txt"])?;
    fs::remove_file(fixture.root.join("unrelated.txt"))?;
    let before = P3Snapshot::capture(&fixture)?;
    let scope = fixture.sd_json(&["submit", "-p", "-n", "-T", "paths.txt"])?;
    assert_eq!(scope["files"][0]["status"], "refused");
    assert_eq!(scope["files"][0]["code"], "namedOwnership");
    assert_eq!(
        scope["files"][0]["owners"],
        serde_json::json!(["default", "named"])
    );
    assert_eq!(scope.get("approvalToken"), Some(&Value::Null));
    before.check_unchanged(&P3Snapshot::capture(&fixture)?, &fixture)?;
    let preview = fixture.sd_json(&["files", "-s", "-p", "-B", "tracked.txt"])?;
    let row = &preview["files"][0];
    assert_eq!(row["owners"], serde_json::json!(["default", "named"]));
    assert_eq!(row["changelist"], "named");
    assert_eq!(preview["head"], fixture.head_id()?);
    assert_eq!(preview.get("remoteTip"), Some(&Value::Null));
    assert_eq!(preview["destinationExists"], false);
    assert!(preview.get("commits").is_none());
    let bound = fixture.sd_json(&["history", "-u", "-B", "-t"])?;
    assert_eq!(bound["head"], preview["head"]);
    assert_eq!(bound["pushEndpointId"], preview["pushEndpointId"]);
    before.check_unchanged(&P3Snapshot::capture(&fixture)?, &fixture)?;
    Ok(())
}

#[test]
fn p3_files_status_distinguishes_remote_presence_after_deletion() -> TestResult {
    let fixture = GoldenFixture::new(&[("gone.txt", "seed\n")])?;
    fixture.sd_json(&["init"])?;
    let before = fixture.head_id()?;
    fixture.sd_json(&["remove", "gone.txt"])?;
    fixture.sd_json(&["submit", "-d", "remove gone.txt"])?;
    let after = fixture.head_id()?;
    for (tip, exists) in [
        (before.as_str(), true),
        (after.as_str(), false),
        ("none", false),
    ] {
        let rows = fixture.sd_json(&["files", "-s", "-r", tip, "gone.txt"])?;
        assert_eq!(rows[0]["remoteExists"], exists);
        assert_eq!(rows[0]["matchesRemoteTip"], false);
        assert_eq!(rows[0]["tracked"], false);
    }
    Ok(())
}

#[test]
fn p3_scoped_files_print_and_filelog_match_subtree_semantics() -> TestResult {
    let fixture = GoldenFixture::new(&[
        ("pkg/top.txt", "top-v1\n"),
        ("pkg/sub/deep.txt", "deep-v1\n"),
        ("other/keep.txt", "keep-v1\n"),
    ])?;
    fixture.sd_json(&["init"])?;
    fixture.write("pkg/top.txt", "top-v2\nneedle\n")?;
    fixture.write("pkg/sub/deep.txt", "deep-v2\n")?;
    fixture.sd_json(&["submit", "-d", "update pkg subtree"])?;

    let direct = fixture.sd_json(&["files", "./pkg/*"])?;
    let direct_paths: Vec<&str> = direct
        .as_array()
        .ok_or("files direct response should be array")?
        .iter()
        .filter_map(|row| row["path"].as_str())
        .collect();
    assert_eq!(direct_paths, vec!["pkg/top.txt"]);

    let recursive = fixture.sd_json(&["files", "./pkg/..."])?;
    let recursive_paths: Vec<&str> = recursive
        .as_array()
        .ok_or("files recursive response should be array")?
        .iter()
        .filter_map(|row| row["path"].as_str())
        .collect();
    assert_eq!(recursive_paths, vec!["pkg/sub/deep.txt", "pkg/top.txt"]);

    let printed = fixture.sd_json(&["print", "./pkg/..."])?;
    let printed_rows = printed.as_array().ok_or("print response should be array")?;
    assert_eq!(printed_rows.len(), 2);
    assert_eq!(printed_rows[0]["path"], "pkg/sub/deep.txt");
    assert_eq!(printed_rows[0]["content"], "deep-v2\n");
    assert_eq!(printed_rows[1]["path"], "pkg/top.txt");
    assert_eq!(printed_rows[1]["content"], "top-v2\nneedle\n");

    let filelog = fixture.sd_json(&["filelog", "-m", "5", "./pkg/..."])?;
    let log_files = filelog["files"]
        .as_array()
        .ok_or("filelog files should be array")?;
    assert_eq!(log_files.len(), 2);
    assert_eq!(log_files[0]["path"], "pkg/sub/deep.txt");
    assert_eq!(
        log_files[0]["revisions"]
            .as_array()
            .ok_or("revisions array")?
            .len(),
        2
    );
    assert_eq!(log_files[1]["path"], "pkg/top.txt");
    assert_eq!(
        log_files[1]["revisions"]
            .as_array()
            .ok_or("revisions array")?
            .len(),
        2
    );

    let searched = fixture.sd_json(&["filelog", "-s", "needle", "./pkg/..."])?;
    let search_files = searched["files"]
        .as_array()
        .ok_or("filelog search files should be array")?;
    assert_eq!(search_files.len(), 2);
    assert_eq!(
        search_files[0]["revisions"]
            .as_array()
            .ok_or("deep search revisions")?
            .len(),
        0
    );
    assert_eq!(
        search_files[1]["revisions"]
            .as_array()
            .ok_or("top search revisions")?
            .len(),
        1
    );
    Ok(())
}

fn p4_laws() -> Vec<Law> {
    laws_for(
        "P4",
        &[
            ("P4-L1", "A conflicting named-stream merge enters conflict state and writes conflict markers.",
             "golden_paths P4; merge/conflicts", &["two divergent named streams"]),
            ("P4-L2", "Read-only inspection remains usable during conflict.",
             "golden_paths P4; D1", &["active merge transaction"]),
            ("P4-L3", "Resolve clears conflict markers and accepted resolution state.",
             "golden_paths P4; resolve", &["regular text file"]),
            ("P4-L4", "Abort restores clean state; continue completes merge and advances HEAD and stream tip.",
             "golden_paths P4; D2", &["valid merge transaction"]),
        ],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum P4Action {
    Merge,
    Conflicts,
    Resolve,
    Abort,
    MergeAgain,
    ResolveAgain,
    Continue,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct P4State {
    in_conflict: bool,
    markers_present: bool,
    tx_exists: bool,
    head_ver: u8,
    stream_tip_ver: u8,
    retried: bool,
    last_action: Option<P4Action>,
}

struct P4StateMachine {
    broken: bool,
}

impl StateMachine for P4StateMachine {
    type State = P4State;
    type Action = P4Action;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![P4State::default()]
    }

    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
        if state.in_conflict {
            let resolve = if state.retried {
                P4Action::ResolveAgain
            } else {
                P4Action::Resolve
            };
            vec![P4Action::Conflicts, resolve, P4Action::Abort]
        } else if state.tx_exists {
            vec![P4Action::Continue]
        } else if state.last_action == Some(P4Action::Abort) && !state.retried {
            vec![P4Action::MergeAgain]
        } else if state.last_action.is_none() {
            vec![P4Action::Merge]
        } else {
            vec![]
        }
    }

    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
        let mut next = state.clone();
        next.last_action = Some(*action);
        match action {
            P4Action::Merge | P4Action::MergeAgain => {
                next.retried = *action == P4Action::MergeAgain;
                next.in_conflict = true;
                next.tx_exists = true;
                next.markers_present = !self.broken;
            }
            P4Action::Conflicts => {}
            P4Action::Resolve | P4Action::ResolveAgain => {
                next.in_conflict = false;
                next.markers_present = false;
            }
            P4Action::Abort => {
                next.in_conflict = false;
                next.markers_present = false;
                next.tx_exists = false;
            }
            P4Action::Continue => {
                next.tx_exists = false;
                next.head_ver += 1;
                next.stream_tip_ver += 1;
            }
        }
        next
    }

    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
        let failure = match state.last_action {
            Some(P4Action::Merge | P4Action::MergeAgain)
                if !state.in_conflict
                    || !state.markers_present
                    || !state.tx_exists
                    || state.head_ver != 0 =>
            {
                Some((
                    "P4-L1",
                    "merge did not materialize its conflict and transaction",
                ))
            }
            Some(P4Action::Conflicts)
                if !state.in_conflict || !state.markers_present || !state.tx_exists =>
            {
                Some(("P4-L2", "conflict inspection changed active conflict state"))
            }
            Some(P4Action::Resolve | P4Action::ResolveAgain)
                if state.in_conflict || state.markers_present || !state.tx_exists =>
            {
                Some((
                    "P4-L3",
                    "resolve did not clear the conflict while keeping the transaction",
                ))
            }
            Some(P4Action::Abort | P4Action::Continue)
                if state.in_conflict
                    || state.markers_present
                    || state.tx_exists
                    || state.head_ver
                        != u8::from(state.last_action == Some(P4Action::Continue)) =>
            {
                Some((
                    "P4-L4",
                    "abort/continue did not complete transaction teardown correctly",
                ))
            }
            _ if state.head_ver != state.stream_tip_ver => {
                Some(("P4-L4", "HEAD and stream tip diverged"))
            }
            _ => None,
        };
        failure
            .into_iter()
            .map(|(law, detail)| violation(law, detail, step_index))
            .collect()
    }
}

#[test]
fn p4_spec_bfs_and_calibration() -> TestResult {
    let laws = p4_laws();
    assert_eq!(laws.len(), 4);
    let valid = P4StateMachine { broken: false };
    let report = explore_bfs(&valid, 128, 10).map_err(|counterexample| {
        std::io::Error::other(format!("P4 BFS violation: {:?}", counterexample.violation))
    })?;
    assert!(report.visited_states >= 10 && report.max_depth_reached >= 5);
    assert_calibration_fails("p4-broken-conflict", "P4-L1", || {
        let broken = P4StateMachine { broken: true };
        match explore_bfs(&broken, 128, 10) {
            Err(counterexample) => {
                assert_eq!(counterexample.trace, [P4Action::Merge]);
                Err(counterexample.violation)
            }
            Ok(_) => Ok(()),
        }
    });
    Ok(())
}

#[test]
fn p4_sidequest_oracle_interrupted_conflict_presentation_is_recoverable() -> TestResult {
    let fixture = GoldenFixture::new(&[("path.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    let started = fixture.sd_json(&["sidequest", "start", "checkpoint", "-s", "off"])?;
    let child = Path::new(started[0]["path"].as_str().ok_or("child path")?);
    let run = |args: &[&str]| -> TestResult<Value> {
        let (code, out, err) =
            crate::support::native_cli::run_in_process_cli(child, &fixture.home, args);
        assert_eq!(code, 0, "{args:?}: {out}{err}");
        Ok(serde_json::from_str::<Value>(&out)?["data"].clone())
    };
    fs::write(child.join("path.txt"), "local\n")?;
    let original = run(&["submit", "-d", "local"])?[0]["commit"].clone();
    fixture.write("path.txt", "upstream\n")?;
    let upstream = fixture.sd_json(&["submit", "-d", "upstream"])?[0]["commit"].clone();
    fixture.sd_json(&["sidequest", "refresh", "checkpoint"])?;
    let paths = WorkspacePaths::new(fixture.root.join(".sd"));
    let repo = Repository::open(child)?;
    let wt = repo.path().file_name().ok_or("worktree")?;
    let marker = paths.merge_transaction_path(wt);
    let mut tx: Value = serde_json::from_slice(&fs::read(&marker)?)?;
    assert_eq!(tx["replay"]["onto"], upstream);
    assert_eq!(tx["mineCommit"], original);
    // Simulate process exit between checkpointing the step and writing its conflicts.
    tx["replay"]["phase"] = "presenting".into();
    fs::write(&marker, serde_json::to_vec(&tx)?)?;
    fs::remove_file(paths.conflicts_path(wt))?;
    assert_eq!(run(&["continue"])?[0]["step"], 1);
    let (code, error, _) = fixture.sd_raw(&["diff", "-s", "checkpoint"]);
    assert_eq!(code, 1);
    assert!(error.contains("paused"), "{error}");
    run(&["abort"])?;
    assert_eq!(fs::read_to_string(child.join("path.txt"))?, "local\n");
    assert_eq!(repo.head()?.peel_to_commit()?.id().to_string(), original);
    assert_eq!(fixture.read("path.txt")?, "upstream\n");
    assert!(!marker.exists());
    Ok(())
}

const P4_TX: &str = "worktrees/main/merge-transaction.json";
const P4_CONFLICT_STORE: &str = "worktrees/main/conflicts.json";
const P4_CONFLICT: &str = "conflict.txt";

#[derive(Clone, Debug)]
struct P4Observed {
    code: i32,
    stdout: String,
    stderr: String,
    conflict_content: String,
    transaction_exists: bool,
    conflict_paths: Vec<String>,
    head_id: String,
    stream_tip: Option<String>,
    work_events: Vec<WriteEvent>,
    sd_events: Vec<WriteEvent>,
}

struct P4OracleDriver {
    fixture: GoldenFixture,
    tracker: RefCell<ReachabilityTracker>,
    initial_head: String,
}

impl P4OracleDriver {
    fn new() -> TestResult<Self> {
        let fixture = GoldenFixture::new(&[("conflict.txt", "base\n")])?;
        fixture.sd_json(&["init"])?;
        fixture.sd_json(&["stream", "create", "mine"])?;
        fixture.sd_json(&["stream", "create", "other"])?;
        fixture.sd_json(&["stream", "switch", "mine"])?;
        fixture.write("conflict.txt", "mine\n")?;
        fixture.sd_json(&["submit", "-d", "mine stream"])?;
        fixture.sd_json(&["stream", "switch", "other"])?;
        fixture.write("conflict.txt", "other\n")?;
        fixture.sd_json(&["submit", "-d", "other stream"])?;
        fixture.sd_json(&["stream", "switch", "mine"])?;
        Ok(Self {
            initial_head: fixture.head_id()?,
            fixture,
            tracker: RefCell::new(ReachabilityTracker::new()),
        })
    }
}

#[test]
fn p4_source_guard_refuses_to_finalize_a_resolved_merge() -> TestResult {
    let driver = P4OracleDriver::new()?;
    let fixture = &driver.fixture;
    let destination = fixture.root.with_file_name("publish.git");
    let remote = Repository::init_bare(&destination)?;
    Repository::open(&fixture.root)?
        .remote("origin", destination.to_str().ok_or("remote path")?)?;
    fixture.sd_json(&["stream", "bind", "origin/mine"])?;
    fixture.sd_raw(&["merge", "other", "-f"]);
    fixture.write(P4_CONFLICT, "resolved\n")?;
    fixture.sd_json(&["resolve", P4_CONFLICT])?;
    let (code, out, _) = fixture.sd_raw(&["submit", "-p", "-s", &driver.initial_head]);
    assert!(code == 1 && out.contains("sd merge continue"), "{out}");
    assert_eq!(fixture.head_id()?, driver.initial_head);
    assert!(remote.is_empty()?);
    fixture.sd_json(&["merge", "continue"])?;
    assert_ne!(fixture.head_id()?, driver.initial_head);
    Ok(())
}

impl OracleDriver for P4OracleDriver {
    type ModelState = P4State;
    type Action = P4Action;
    type Observed = P4Observed;

    fn reset(&mut self) {}

    fn apply_model(&mut self, state: &mut Self::ModelState, action: &Self::Action) {
        *state = P4StateMachine { broken: false }.step(state, action);
    }

    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
        let before_root = self.fixture.snapshot_root().expect("P4 worktree snapshot");
        let before_sd = self.fixture.snapshot_sd().expect("P4 .sd snapshot");
        let (code, stdout, stderr) = match action {
            P4Action::Merge | P4Action::MergeAgain => {
                self.fixture.sd_raw(&["merge", "other", "-f"])
            }
            P4Action::Conflicts => self.fixture.sd_raw(&["conflicts"]),
            P4Action::Resolve | P4Action::ResolveAgain => {
                let content = if *action == P4Action::Resolve {
                    "resolved mine\n"
                } else {
                    "resolved final\n"
                };
                self.fixture
                    .write(P4_CONFLICT, content)
                    .expect("P4 resolve bytes");
                self.fixture.sd_raw(&["resolve", P4_CONFLICT])
            }
            P4Action::Abort => self.fixture.sd_raw(&["abort"]),
            P4Action::Continue => self.fixture.sd_raw(&["continue"]),
        };
        let after_root = self.fixture.snapshot_root().expect("P4 worktree snapshot");
        let after_sd = self.fixture.snapshot_sd().expect("P4 .sd snapshot");
        let paths = WorkspacePaths::from_repo_root(&self.fixture.root);
        let conflict_path = paths.conflicts_path("main");
        let conflict_paths = match fs::read(conflict_path) {
            Ok(bytes) => {
                let store: Value = serde_json::from_slice(&bytes).expect("P4 conflicts JSON");
                store["conflicts"]
                    .as_array()
                    .expect("P4 conflict records")
                    .iter()
                    .map(|conflict| {
                        conflict["path"]
                            .as_str()
                            .expect("P4 conflict record path")
                            .to_owned()
                    })
                    .collect()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("P4 reading conflict state: {error}"),
        };
        let stream_tip = self.fixture.streams_json().expect("P4 streams JSON")["streams"]["mine"]
            ["tip"]
            .as_str()
            .map(str::to_owned);
        P4Observed {
            code,
            stdout,
            stderr,
            conflict_content: self.fixture.read(P4_CONFLICT).expect("P4 conflict file"),
            transaction_exists: paths.merge_transaction_path("main").exists(),
            conflict_paths,
            head_id: self.fixture.head_id().expect("P4 HEAD"),
            stream_tip,
            work_events: self.fixture.worktree_events(&before_root, &after_root),
            sd_events: state_events(before_sd.as_ref(), after_sd.as_ref()),
        }
    }

    fn check_step(
        &self,
        model: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation> {
        let action = model.last_action.expect("P4 model action");
        let law = match action {
            P4Action::Merge | P4Action::MergeAgain => "P4-L1",
            P4Action::Conflicts => "P4-L2",
            P4Action::Resolve | P4Action::ResolveAgain => "P4-L3",
            P4Action::Abort | P4Action::Continue => "P4-L4",
        };
        require(observed.code == 0, law, || {
            format!(
                "{action:?} failed: stdout={} stderr={}",
                observed.stdout, observed.stderr
            )
        })?;
        let content = &observed.conflict_content;
        let marker_lines = ["<<<<<<<", "=======", ">>>>>>>"]
            .map(|fence| content.lines().any(|line| line.starts_with(fence)));
        let expected_conflicts: &[&str] = if model.in_conflict {
            &[P4_CONFLICT]
        } else {
            &[]
        };
        require(
            marker_lines == [model.markers_present; 3]
                && observed.transaction_exists == model.tx_exists
                && observed.conflict_paths == expected_conflicts
                && observed.stream_tip.as_deref() == Some(observed.head_id.as_str())
                && (observed.head_id == self.initial_head) == (model.head_ver == 0),
            law,
            || format!("{action:?} diverged: model={model:?}, observed={observed:?}"),
        )?;
        let work_modified = matches!(observed.work_events.as_slice(),
            [WriteEvent::Modified(path)] if path == P4_CONFLICT);
        let trace_ok = match action {
            P4Action::Merge | P4Action::MergeAgain => {
                work_modified
                    && observed.sd_events.iter().any(|event| {
                        matches!(
                            event, WriteEvent::Created(path) if Path::new(path) == Path::new(P4_TX)
                        )
                    })
            }
            P4Action::Conflicts => {
                let output: Value = serde_json::from_str(&observed.stdout).map_err(|error| {
                    violation(law, format!("invalid conflicts JSON: {error}"), 0)
                })?;
                observed.work_events.is_empty()
                    && observed.sd_events.iter().all(
                        |event| matches!(event, WriteEvent::Modified(path) if path == "meta.json"),
                    )
                    && output["ok"] == true
                    && output["data"].as_array().is_some_and(|records| {
                        records.len() == 1 && records[0]["path"] == P4_CONFLICT
                    })
            }
            P4Action::Resolve | P4Action::ResolveAgain => {
                let expected = if model.retried {
                    "resolved final\n"
                } else {
                    "resolved mine\n"
                };
                work_modified
                    && observed.conflict_content == expected
                    && observed.sd_events.iter().any(|event| {
                        matches!(
                            event, WriteEvent::Modified(path) if Path::new(path) == Path::new(P4_CONFLICT_STORE)
                        )
                    })
            }
            P4Action::Abort | P4Action::Continue => {
                let removed_tx = observed.sd_events.iter().any(|event| {
                    matches!(
                        event, WriteEvent::Deleted(path) if Path::new(path) == Path::new(P4_TX)
                    )
                });
                if action == P4Action::Abort {
                    removed_tx && work_modified && observed.conflict_content == "mine\n"
                } else {
                    let expected = if model.retried {
                        "resolved final\n"
                    } else {
                        "resolved mine\n"
                    };
                    removed_tx
                        && observed.conflict_content == expected
                        && observed.sd_events.iter().any(|event| {
                            matches!(
                                event, WriteEvent::Modified(path) if path == "streams.json"
                            )
                        })
                }
            }
        };
        require(trace_ok, law, || {
            format!("unexpected {action:?} trace: {observed:?}")
        })?;
        let mut tracker = self.tracker.borrow_mut();
        if action == P4Action::Abort {
            tracker.record_branch("P4-abort");
        } else {
            tracker.record_law(law);
        }
        Ok(())
    }
}

#[test]
fn p3_history_auto_requires_live_outgoing_only() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "seed\n")])?;
    fixture.sd_json(&["init"])?;
    for args in [
        &["history", "-t"][..],
        &["history", "-u", "-t", "-l"],
        &["history", "-u", "-t", "-r", "none"],
        &["history", "-u", "-x", "-t"],
        &["history", "-u", "-B", "-l"],
        &["history", "-u", "-B", "-r", "none"],
    ] {
        let (code, out, err) = fixture.sd_raw(args);
        assert_eq!(code, 1, "{args:?}: {out} {err}");
        assert!(
            out.contains(if args.contains(&"-B") {
                "-B requires live -u without -l or -r"
            } else {
                "-t requires live -u without -x, -l or -r"
            }),
            "{out}"
        );
    }
    Ok(())
}

/// A report must show the size of the work, because time alone does not explain a slow diff.
#[test]
fn p3_diff_report_counts_the_files_and_bytes_that_it_reads() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "0\n"), ("b.txt", "0\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("a.txt", "123\n")?;
    fixture.write("b.txt", "12345\n")?;
    let (_, stdout, _) = fixture.sd_raw(&["diff", "-v", "stat", "-z"]);
    let envelope: Value = serde_json::from_str(&stdout)?;
    let report = &envelope["performance"];
    let count = |name: &str| {
        let mut events = report["events"].as_array().into_iter().flatten();
        events
            .find(|event| event["name"] == name)
            .map(|event| event["value"].clone())
    };
    assert_eq!(count("diff:files"), Some(2.into()), "{report}");
    assert_eq!(count("diff:bytes-read"), Some(14.into()), "{report}");
    Ok(())
}

#[test]
fn p3_history_outgoing_full_history_includes_file_hashes() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "seed\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "outgoing\nline two\n")?;
    fixture.sd_json(&["submit", "-d", "P3 outgoing full history"])?;

    let result = fixture.sd_json(&["history", "-u", "-l", "-m", "10"])?;
    assert_eq!(result["fullHistory"], true);
    assert_eq!(result.get("pushEndpoint"), Some(&serde_json::Value::Null));
    assert_eq!(result.get("pushEndpointId"), Some(&serde_json::Value::Null));
    assert_eq!(result["base"], serde_json::Value::Null);
    let commits = result["commits"]
        .as_array()
        .ok_or("history commits array")?;
    let commit = commits
        .iter()
        .find(|record| record["subject"] == "P3 outgoing full history")
        .ok_or("outgoing submitted commit missing")?;
    let file = commit["files"]
        .as_array()
        .and_then(|files| files.iter().find(|record| record["path"] == "tracked.txt"))
        .ok_or("tracked.txt outgoing file missing")?;
    assert_eq!(file["status"], "modified");
    assert!(file["blobOid"].is_string());
    assert!(file["sha256"].is_string());
    assert!(file["crlfSha256"].is_string());

    let filtered = fixture.sd_json(&["history", "-u", "-l", "-m", "1", "tracked.txt"])?;
    let filtered_commits = filtered["commits"]
        .as_array()
        .ok_or("filtered history commits array")?;
    assert_eq!(filtered_commits.len(), 1);
    assert_eq!(filtered_commits[0]["files"][0]["path"], "tracked.txt");
    assert_eq!(filtered_commits[0]["files"][0]["sha256"], file["sha256"]);
    assert_eq!(
        filtered_commits[0]["files"][0]["crlfSha256"],
        file["crlfSha256"]
    );

    let repeat = fixture.sd_json(&["history", "-u", "-l", "-m", "1", "tracked.txt"])?;
    assert_eq!(repeat["commits"], filtered["commits"]);

    fixture.sd_json(&["move", "tracked.txt", "renamed.txt"])?;
    fixture.sd_json(&["submit", "-d", "rename tracked file"])?;
    for selector in ["tracked.txt", "renamed.txt"] {
        let history = fixture.sd_json(&["history", "-u", "-l", "-m", "1", selector])?;
        let renamed = &history["commits"][0]["files"][0];
        assert_eq!(renamed["oldPath"], "tracked.txt");
        assert_eq!(renamed["path"], "renamed.txt");
        assert_eq!(renamed["status"], "renamed");
        assert_eq!(renamed["sha256"], file["sha256"]);
    }
    Ok(())
}

#[test]
fn p4_oracle_write_trace() -> TestResult {
    let mut driver = P4OracleDriver::new()?;
    let actions = [
        P4Action::Merge,
        P4Action::Conflicts,
        P4Action::Abort,
        P4Action::MergeAgain,
        P4Action::ResolveAgain,
        P4Action::Continue,
    ];
    run_history(&mut driver, P4State::default(), &actions).map_err(history_error)?;
    driver
        .tracker
        .borrow()
        .assert_all_reached(&["P4-L1", "P4-L2", "P4-L3", "P4-L4", "P4-abort"])?;
    Ok(())
}

/// The handlers themselves reject long names, not only the public argument check.
#[test]
fn p1_p3_p4_command_handlers_accept_only_single_letter_switches(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "soda-p1_p3_p4_command_handlers_accept_only_single_letter_switches-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root)?;
    git2::Repository::init(&root)?;
    soda_rs::lifecycle::init(&root, &[])?;
    let args = |values: &[&str]| {
        values
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>()
    };
    assert!(soda_rs::status::run(&args(&["-s"]), &root)?.is_object());
    let error = soda_rs::status::run(&args(&["--summary"]), &root).unwrap_err();
    assert!(error.to_string().contains("usage: status [-s]"), "{error}");
    for flag in ["--preview", "--publish"] {
        let error = soda_rs::repair::run(&args(&[flag]), &root).unwrap_err();
        assert!(
            format!("{error:?}").contains("unknown repair argument"),
            "{error:?}"
        );
    }
    for flag in ["--continue", "--abort", "--force"] {
        let error = soda_rs::merge::run(&args(&[flag]), &root).unwrap_err();
        assert!(error.to_string().contains("usage: merge"), "{error}");
    }
    for flag in ["--changelist", "--stream", "--from", "--to", "--from-dpk"] {
        assert!(
            soda_rs::diff::run(&args(&[flag, "default"]), &root).is_err(),
            "{flag}"
        );
    }
    fs::remove_dir_all(&root)?;
    Ok(())
}

/// Reads the owner of each hunk as `(changelist, first line)`.
fn hunk_owners(fixture: &GoldenFixture) -> TestResult<Vec<(String, u64)>> {
    let chunks = fixture.sd_json(&["chunks", "tracked.txt"])?;
    Ok(chunks
        .as_array()
        .ok_or("chunks must return a list")?
        .iter()
        .map(|chunk| {
            (
                chunk["cl"].as_str().unwrap_or_default().to_owned(),
                chunk["worktreeStart"].as_u64().unwrap_or_default(),
            )
        })
        .collect())
}

fn submitted_count(fixture: &GoldenFixture) -> TestResult<usize> {
    let history = fixture.sd_json(&["history"])?;
    Ok(history["submitted"]
        .as_array()
        .ok_or("history must list submitted changes")?
        .len())
}

fn head_text(fixture: &GoldenFixture) -> TestResult<String> {
    let printed = fixture.sd_json(&["print", "tracked.txt@HEAD"])?;
    Ok(printed[0]["content"]
        .as_str()
        .ok_or("print must return content")?
        .replace("\r\n", "\n"))
}

/// A submit moves HEAD, so the diff can cut the hunks of other changelists in a new way. They
/// must keep their owner although no byte in the worktree changed.
#[test]
fn p2_submit_keeps_the_hunks_of_other_changelists() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "1\n2\n3\n4\n5\n6\n7\n8\n")])?;
    fixture.sd_json(&["init"])?;
    let work = "1\nnew\n2\n3\nsame\n4\n5\n6\nsame\n7\n8 end\n";
    fixture.write("tracked.txt", work)?;
    for (name, line) in [("one", 2), ("two", 5), ("three", 9)] {
        fixture.sd_json(&["chunk", "-c", name, &format!("tracked.txt:{line}-{line}")])?;
    }
    fixture.sd_json(&["submit", "-c", "one", "-d", "one"])?;
    let owned = |name: &str, line| (name.to_owned(), line);
    assert_eq!(
        hunk_owners(&fixture)?,
        [owned("two", 5), owned("three", 9), owned("default", 11)]
    );
    fixture.sd_json(&["submit", "-c", "three", "-d", "three"])?;
    assert_eq!(head_text(&fixture)?, "1\nnew\n2\n3\n4\n5\n6\nsame\n7\n8\n");
    assert_eq!(
        hunk_owners(&fixture)?,
        [owned("two", 5), owned("default", 11)]
    );
    fixture.sd_json(&["submit", "-c", "two", "-d", "two"])?;
    assert_eq!(hunk_owners(&fixture)?, [owned("default", 11)]);
    fixture.sd_json(&["submit", "-d", "rest"])?;
    assert_eq!(head_text(&fixture)?, work);
    Ok(())
}

/// A submit must publish all lines of its changelist or change nothing.
#[test]
fn p2_submit_refuses_edited_or_missing_lines_instead_of_reporting_success() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "1\n2\n3\n4\n5\n6\n7\n8\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "1\nB\n3\n4\n5\n6\nG\n8\n")?;
    fixture.sd_json(&["chunk", "-c", "one", "tracked.txt:2-2"])?;
    fixture.sd_json(&["chunk", "-c", "two", "tracked.txt:7-7"])?;
    let commits = submitted_count(&fixture)?;

    let (code, error, _) = fixture.sd_raw(&["submit", "-d", "nothing"]);
    assert_ne!(
        code, 0,
        "default owns no line, so this must not make an empty commit"
    );
    assert!(error.contains("owns no changed lines"), "{error}");

    let work = "1\nB\nB2\n3\n4\n5\n6\nG\n8\n";
    fixture.write("tracked.txt", work)?;
    for args in [
        &["submit", "-c", "one", "-d", "one"][..],
        &["submit", "-d", "rest"][..],
    ] {
        let (code, error, _) = fixture.sd_raw(args);
        assert_ne!(code, 0, "{args:?}");
        assert!(error.contains("2-3 (one)"), "must name the lines: {error}");
        assert!(
            error.contains("sd chunk -c"),
            "must name the repair: {error}"
        );
    }
    assert_eq!(
        submitted_count(&fixture)?,
        commits,
        "a refusal must not commit"
    );
    let opened = fixture.sd_json(&["opened"])?;
    assert!(
        opened["diagnostics"].to_string().contains("2-3 (one)"),
        "opened must warn before the submit: {opened}"
    );

    fixture.sd_json(&["submit", "-c", "two", "-d", "two"])?;
    let (code, _, _) = fixture.sd_raw(&["submit", "-c", "one", "-d", "one"]);
    assert_ne!(
        code, 0,
        "the claim must survive a submit of another changelist"
    );

    fixture.sd_json(&["chunk", "-c", "one", "tracked.txt:2-3"])?;
    assert_eq!(
        fixture.sd_json(&["opened"])?["diagnostics"],
        serde_json::json!([]),
        "the repair must clear the warning"
    );
    fixture.sd_json(&["submit", "-c", "one", "-d", "one"])?;
    assert_eq!(head_text(&fixture)?, work);
    assert_eq!(submitted_count(&fixture)?, commits + 2);
    Ok(())
}

/// Releasing an edited hunk gives it to default and ends the claim of its old changelist.
#[test]
fn p2_released_edited_hunk_belongs_to_default() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "1\n2\n3\n4\n5\n6\n7\n8\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "1\nB\n3\n4\n5\n6\nG\n8\n")?;
    fixture.sd_json(&["chunk", "-c", "one", "tracked.txt:2-2"])?;
    fixture.sd_json(&["chunk", "-c", "two", "tracked.txt:7-7"])?;
    fixture.write("tracked.txt", "1\nB\nC\n4\n5\n6\nG\n8\n")?;
    assert_ne!(fixture.sd_raw(&["submit", "-d", "blocked"]).0, 0);
    fixture.sd_json(&["chunk", "-u", "tracked.txt:2-3"])?;
    fixture.sd_json(&["submit", "-d", "released"])?;
    assert_eq!(head_text(&fixture)?, "1\nB\nC\n4\n5\n6\n7\n8\n");
    assert_eq!(hunk_owners(&fixture)?, [("two".to_owned(), 7)]);
    Ok(())
}

/// Reads a recovery image without the product reader, so that the test is an independent check.
fn image_payloads(fixture: &GoldenFixture, image: &Path) -> TestResult<BTreeMap<String, Vec<u8>>> {
    let bytes = fs::read(image)?;
    let mut parts = bytes.splitn(3, |byte| *byte == b'\n');
    parts.next().ok_or("image magic")?;
    let header: Value = serde_json::from_slice(parts.next().ok_or("image header")?)?;
    let raw = parts.next().ok_or("image content")?;
    let mut payloads = match header["base"].as_str() {
        Some(base) => image_payloads(fixture, &image.with_file_name(base))?,
        None => BTreeMap::new(),
    };
    for rel in header["absent"].as_array().into_iter().flatten() {
        payloads.remove(rel.as_str().ok_or("absent path")?);
    }
    let repository = Repository::open(&fixture.root)?;
    for (rel, id) in header["blobs"].as_object().into_iter().flatten() {
        let blob = repository.find_blob(id.as_str().ok_or("blob id")?.parse()?)?;
        payloads.insert(rel.clone(), blob.content().to_vec());
    }
    for (rel, entry) in header["raw"].as_object().into_iter().flatten() {
        let start = usize::try_from(entry[1].as_u64().ok_or("offset")?)?;
        let end = start + usize::try_from(entry[2].as_u64().ok_or("length")?)?;
        payloads.insert(rel.clone(), raw[start..end].to_vec());
    }
    Ok(payloads)
}

fn undo_dir(fixture: &GoldenFixture) -> PathBuf {
    WorkspacePaths::from_repo_root(&fixture.root).journal_undo_dir()
}

fn set_format_version(fixture: &GoldenFixture, version: u8) -> TestResult {
    let path = fixture.root.join(".sd/meta.json");
    let mut metadata: Value = serde_json::from_slice(&fs::read(&path)?)?;
    metadata["version"] = version.into();
    fs::write(path, serde_json::to_vec_pretty(&metadata)?)?;
    Ok(())
}

/// Rewrites all undo data in the version 1 layout, with one folder for each snapshot.
fn downgrade_to_version_1(fixture: &GoldenFixture) -> TestResult {
    let snapshots = undo_dir(fixture).join("snapshots");
    let mut folders = Vec::new();
    for entry in fs::read_dir(&snapshots)? {
        let image = entry?.path();
        let manifest = soda_rs::undo::read_snapshot_manifest(&image)?;
        folders.push((image.clone(), manifest, image_payloads(fixture, &image)?));
    }
    for (path, manifest, payloads) in folders {
        fs::remove_file(&path)?;
        for (rel, bytes) in payloads {
            let target = path.join(rel);
            fs::create_dir_all(target.parent().ok_or("payload parent")?)?;
            fs::write(target, bytes)?;
        }
        // A version 1 manifest holds the number of files, not their names.
        let mut value = serde_json::to_value(&manifest)?;
        for group in ["workspaceFiles", "worktreeFiles", "sidequests"] {
            value[group] = value[group].as_array().map_or(0, Vec::len).into();
        }
        if value["sidequests"] != 0 {
            let registry: Value = serde_json::from_slice(&fs::read(path.join("sidequests.json"))?)?;
            value["sidequests"] = registry["sidequests"]
                .as_object()
                .map_or(0, serde_json::Map::len)
                .into();
        }
        fs::write(path.join("manifest.json"), serde_json::to_vec(&value)?)?;
    }
    set_format_version(fixture, 1)
}

fn undo_history(fixture: &GoldenFixture) -> TestResult<Value> {
    Ok(serde_json::from_slice(&fs::read(
        undo_dir(fixture).join("history.json"),
    )?)?)
}

fn top_event(fixture: &GoldenFixture, stack: &str) -> TestResult<String> {
    let history = undo_history(fixture)?;
    let operation = history[stack]
        .as_array()
        .and_then(|operations| operations.last())
        .ok_or("the stack is empty")?;
    Ok(operation["eventId"].as_str().ok_or("event id")?.to_owned())
}

/// Submits three CRLF versions, then undoes the last one over unsaved work.
fn upgrade_fixture() -> TestResult<GoldenFixture> {
    let fixture = GoldenFixture::new(&[("tracked.txt", "0\r\n")])?;
    fixture.sd_json(&["init"])?;
    for text in ["1\r\n", "2\r\n", "3\r\n"] {
        fixture.write("tracked.txt", text)?;
        fixture.sd_json(&["submit", "-d", text.trim()])?;
    }
    fixture.write("tracked.txt", "unsaved\r\n")?;
    let event = top_event(&fixture, "undo")?;
    fixture.sd_json(&["undo", &event])?;
    Ok(fixture)
}

/// An unsupported format must stop every normal command before it changes a byte, and the upgrade
/// must keep undo, redo, and the set-aside work of an undo.
#[test]
fn p1_old_undo_format_stops_commands_until_doctor_fix_upgrades_it() -> TestResult {
    let fixture = upgrade_fixture()?;
    downgrade_to_version_1(&fixture)?;
    let event = top_event(&fixture, "undo")?;
    let before = fixture.snapshot_root()?;
    for args in [
        vec!["status"],
        vec!["change", "new"],
        vec!["submit", "-d", "blocked"],
        vec!["undo", event.as_str()],
        vec!["vdiff", "tracked.txt"],
    ] {
        let (code, stdout, _) = fixture.sd_raw(&args);
        let reply: Value = serde_json::from_str(&stdout)?;
        assert_eq!(code, 1, "{args:?}: {reply}");
        assert_eq!(
            reply["error"],
            "soda: this repository uses an older undo format (version 1). This sd needs version 2. Nothing was changed."
        );
        assert_eq!(reply["reason"], "repo-upgrade-required");
        assert_eq!(
            (&reply["foundVersion"], &reply["requiredVersion"]),
            (&1.into(), &2.into())
        );
        assert!(reply["hint"]
            .as_str()
            .is_some_and(|hint| hint.starts_with("Run `sd doctor fix`")));
        assert_eq!(fixture.snapshot_root()?, before, "{args:?} changed files");
    }
    assert_eq!(fixture.sd_raw(&["help"]).0, 0);
    let (code, stdout, _) = fixture.sd_raw(&["doctor"]);
    assert_eq!(code, 1);
    assert!(stdout.contains("converts 3 saved operation(s)"), "{stdout}");
    assert_eq!(fixture.snapshot_root()?, before, "doctor changed files");

    let fixed = fixture.sd_json(&["doctor", "fix"])?;
    assert!(fixed.to_string().contains("\"converted\":3"), "{fixed}");
    assert!(!undo_dir(&fixture).join("snapshots-v1").exists());
    assert!(!undo_dir(&fixture).join("unreadable").exists());
    fixture.sd_json(&["doctor"])?;
    let event = top_event(&fixture, "redo")?;
    fixture.sd_json(&["redo", &event])?;
    assert_eq!(fixture.read("tracked.txt")?, "unsaved\r\n");
    for expected in ["3", "2", "1"] {
        let event = top_event(&fixture, "undo")?;
        fixture.sd_json(&["undo", &event])?;
        assert_eq!(fixture.read("tracked.txt")?, format!("{expected}\r\n"));
    }
    Ok(())
}

#[test]
fn p1_newer_format_is_refused_and_doctor_fix_replaces_it_after_a_backup() -> TestResult {
    let fixture = upgrade_fixture()?;
    set_format_version(&fixture, 3)?;
    let before = fixture.snapshot_root()?;
    let (code, stdout, _) = fixture.sd_raw(&["status"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("This repository needs a newer sd."),
        "{stdout}"
    );
    let (code, stdout, _) = fixture.sd_raw(&["doctor"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("a newer sd wrote this repository data"),
        "{stdout}"
    );
    assert_eq!(fixture.snapshot_root()?, before, "doctor changed files");

    let newer = fs::read(fixture.root.join(".sd/meta.json"))?;
    let fixed = fixture.sd_json(&["doctor", "fix"])?;
    let backup = fixed
        .as_array()
        .ok_or("records")?
        .iter()
        .find_map(|record| record["backup"].as_str())
        .ok_or("backup folder")?;
    assert_eq!(fs::read(Path::new(backup).join(".sd/meta.json"))?, newer);
    fixture.sd_json(&["status"])?;
    assert_eq!(fixture.sd_json(&["doctor"])?, json!([]));
    Ok(())
}

/// A damaged old snapshot removes that operation and older ones. Newer ones must still work.
#[test]
fn p1_upgrade_keeps_newer_operations_when_an_old_snapshot_is_damaged() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "0\n")])?;
    fixture.sd_json(&["init"])?;
    for text in ["1\n", "2\n", "3\n"] {
        fixture.write("tracked.txt", text)?;
        fixture.sd_json(&["submit", "-d", text.trim()])?;
    }
    downgrade_to_version_1(&fixture)?;
    let history = undo_history(&fixture)?;
    let damaged = history["undo"][1]["eventId"].as_str().ok_or("event")?;
    let payload = format!("snapshots/{damaged}-before/worktree/tracked.txt");
    fs::write(undo_dir(&fixture).join(payload), "damaged")?;

    let fixed = fixture.sd_json(&["doctor", "fix"])?.to_string();
    assert!(
        fixed.contains(&format!("removed operation {damaged}")),
        "{fixed}"
    );
    let kept = format!("unreadable/{damaged}-before/worktree/tracked.txt");
    assert_eq!(fs::read(undo_dir(&fixture).join(kept))?, b"damaged");
    assert!(!undo_dir(&fixture).join("snapshots-v1").exists());
    let after = undo_history(&fixture)?;
    assert_eq!(after["undo"].as_array().map(Vec::len), Some(1));
    assert_eq!(after["undo"][0], history["undo"][2]);
    let head = fixture.head_id()?;
    let event = top_event(&fixture, "undo")?;
    fixture.sd_json(&["undo", &event])?;
    assert_ne!(fixture.head_id()?, head);
    Ok(())
}

/// The first sd was not written in Rust. Its state hash covers data that a snapshot does not hold,
/// so only the file counts and the JSON files can show damage.
#[test]
fn p1_upgrade_keeps_undo_data_of_the_first_sd() -> TestResult {
    for damage in ["none", "missing file", "invalid json"] {
        let fixture = GoldenFixture::new(&[("tracked.txt", "0\n")])?;
        fixture.sd_json(&["init"])?;
        for text in ["1\n", "2\n", "3\n"] {
            fixture.write("tracked.txt", text)?;
            fixture.sd_json(&["submit", "-d", text.trim()])?;
        }
        downgrade_to_version_1(&fixture)?;
        let mut history = undo_history(&fixture)?;
        for operation in history["undo"].as_array_mut().ok_or("undo")? {
            for side in ["before", "after"] {
                let reference = &mut operation[side];
                let folder = Path::new(reference["file"].as_str().ok_or("file")?).to_path_buf();
                let hash = "ab".repeat(32);
                reference["stateHash"] = hash.as_str().into();
                let path = folder.join("manifest.json");
                let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
                manifest["stateHash"] = hash.into();
                manifest["createdAt"] = "2026-07-28T23:40:49.796Z".into();
                fs::write(path, serde_json::to_vec(&manifest)?)?;
            }
        }
        let path = undo_dir(&fixture).join("history.json");
        fs::write(path, serde_json::to_vec(&history)?)?;
        let oldest = history["undo"][0]["before"]["file"].as_str();
        let oldest = Path::new(oldest.ok_or("oldest")?);
        match damage {
            "missing file" => fs::remove_file(oldest.join("worktree/tracked.txt"))?,
            "invalid json" => {
                let after = history["undo"][0]["after"]["file"].as_str();
                let after = Path::new(after.ok_or("after")?);
                fs::write(after.join("workspace/worktrees/main/pending.json"), "{")?;
            }
            _ => {}
        }

        fixture.sd_json(&["doctor", "fix"])?;
        let kept = if damage == "none" { 3 } else { 2 };
        let after = undo_history(&fixture)?;
        assert_eq!(
            after["undo"].as_array().map(Vec::len),
            Some(kept),
            "{damage}"
        );
        for expected in ["3", "2", "1"].into_iter().take(kept) {
            let head = fixture.head_id()?;
            let event = top_event(&fixture, "undo")?;
            fixture.sd_json(&["undo", &event])?;
            assert_ne!(fixture.head_id()?, head);
            assert_eq!(fixture.read("tracked.txt")?, format!("{expected}\n"));
        }
    }
    Ok(())
}

/// One command must reach every repository in a folder, and a failure must not stop the others.
#[test]
fn p1_doctor_checks_and_repairs_each_repository_in_a_folder() -> TestResult {
    let caller = GoldenFixture::new(&[("tracked.txt", "0\n")])?;
    let folder = caller.base.join("many");
    let place = |relative: &str, version: u8| -> TestResult<PathBuf> {
        let fixture = GoldenFixture::new(&[("tracked.txt", "0\n")])?;
        fixture.sd_json(&["init"])?;
        set_format_version(&fixture, version)?;
        let target = folder.join(relative);
        fs::create_dir_all(target.parent().ok_or("parent")?)?;
        fs::rename(&fixture.root, &target)?;
        Ok(target)
    };
    let newer = place("a-newer", 3)?;
    let old = place("group/old", 1)?;
    let hidden = place(".tool/hidden", 1)?;
    let packages = place("node_modules/package", 1)?;
    let nested = place("group/old/nested", 1)?;
    fs::create_dir_all(folder.join("not-a-repository/.sd"))?;
    let version = |root: &Path| -> TestResult<Value> {
        let bytes = fs::read(root.join(".sd/meta.json"))?;
        Ok(serde_json::from_slice::<Value>(&bytes)?["version"].clone())
    };
    let argument = folder.to_str().ok_or("folder")?;
    let run = |args: &[&str], expected: i32| -> TestResult<Vec<Value>> {
        let (code, stdout, _) = caller.sd_raw(args);
        assert_eq!(code, expected, "{stdout}");
        let reply: Value = serde_json::from_str(&stdout)?;
        Ok(reply["data"].as_array().ok_or("data")?.clone())
    };
    let paths = |records: &[Value]| -> Vec<Value> {
        records
            .iter()
            .map(|record| record["path"].clone())
            .collect()
    };
    let old: PathBuf = old.components().collect();
    let expected = vec![serde_json::json!(newer), serde_json::json!(old)];

    let checked = run(&["doctor", "-w", argument], 1)?;
    assert_eq!(paths(&checked), expected);
    assert_eq!(
        (&checked[0]["ok"], &checked[1]["ok"]),
        (&false.into(), &false.into())
    );
    assert!(
        checked[1]["findings"].to_string().contains("undo format"),
        "{checked:?}"
    );
    assert_eq!(version(&old)?, 1, "doctor changed a repository");

    let fixed = run(&["doctor", "fix", "-w", argument], 0)?;
    assert_eq!(paths(&fixed), expected);
    assert_eq!(
        (&fixed[0]["ok"], &fixed[1]["ok"]),
        (&true.into(), &true.into()),
        "{fixed:?}"
    );
    assert_eq!(version(&newer)?, 2);
    assert_eq!(version(&old)?, 2);
    for skipped in [hidden, packages, nested] {
        assert_eq!(version(&skipped)?, 1, "{}", skipped.display());
    }

    let empty = folder.join("not-a-repository");
    let (code, stdout, _) = caller.sd_raw(&["doctor", "-w", empty.to_str().ok_or("empty")?]);
    assert_eq!(code, 1);
    assert!(stdout.contains("found no sd repository"), "{stdout}");
    let hooks = [
        "doctor",
        "fix",
        "-w",
        argument,
        "-p",
        argument,
        "-o",
        "backup.zip",
    ];
    assert!(caller.sd_raw(&hooks).1.contains("usage: sd doctor"));
    Ok(())
}

/// The upgrade renames two folders and then publishes the version. A stop between any two of
/// these steps must leave data that the next run completes.
#[test]
fn p1_upgrade_completes_after_a_stop_at_each_step() -> TestResult {
    for step in [
        "staging built",
        "old folder renamed",
        "version not published",
        "old folder not deleted",
    ] {
        let fixture = upgrade_fixture()?;
        downgrade_to_version_1(&fixture)?;
        let undo = undo_dir(&fixture);
        let (snapshots, staging) = (undo.join("snapshots"), undo.join("snapshots-v2-staging"));
        if step == "staging built" {
            fs::create_dir_all(&staging)?;
            fs::write(staging.join("partial"), "partial")?;
        } else {
            fixture.sd_json(&["doctor", "fix"])?;
            fs::create_dir_all(undo.join("snapshots-v1/old"))?;
            if step == "old folder not deleted" {
                assert_eq!(fixture.sd_raw(&["doctor"]).0, 1);
            } else {
                set_format_version(&fixture, 1)?;
            }
            if step == "old folder renamed" {
                fs::rename(&snapshots, &staging)?;
            }
        }
        fixture.sd_json(&["doctor", "fix"])?;
        assert!(!staging.exists(), "{step}");
        assert!(!undo.join("snapshots-v1").exists(), "{step}");
        fixture.sd_json(&["doctor"])?;
        let event = top_event(&fixture, "redo")?;
        fixture.sd_json(&["redo", &event])?;
        assert_eq!(fixture.read("tracked.txt")?, "unsaved\r\n", "{step}");
    }
    Ok(())
}

/// Writes the version 1 transaction file of an undo or redo that stopped while it changed files.
fn write_version_1_restore(
    fixture: &GoldenFixture,
    direction: &str,
    restore: &Value,
    before: &Value,
    after: &Value,
    phase: &str,
) -> TestResult {
    let stack = if direction == "undo" { "redo" } else { "undo" };
    let moved = after[stack].as_array().and_then(|list| list.last());
    let journal = serde_json::json!({
        "version": 1,
        "direction": direction,
        "eventId": moved.ok_or("moved operation")?["eventId"],
        "historyPath": undo_dir(fixture).join("history.json"),
        "snapshotDir": restore["file"],
        "phase": phase,
        "historyBefore": before,
        "historyAfter": after,
    });
    fs::write(
        undo_dir(fixture).join("restore-transaction.json"),
        serde_json::to_vec(&journal)?,
    )?;
    Ok(())
}

/// Version 1 could not continue after a stopped undo. The upgrade must make it possible to finish,
/// and must keep the set-aside work that only the transaction file names.
#[test]
fn p1_upgrade_lets_a_stopped_version_1_undo_or_redo_finish() -> TestResult {
    for phase in ["prepared", "payload-applied"] {
        let fixture = upgrade_fixture()?;
        downgrade_to_version_1(&fixture)?;
        let after = undo_history(&fixture)?;
        let mut before = after.clone();
        let mut operation = before["redo"]
            .as_array_mut()
            .and_then(Vec::pop)
            .ok_or("undone operation")?;
        let event = operation["eventId"].as_str().ok_or("event")?.to_owned();
        operation
            .as_object_mut()
            .ok_or("operation")?
            .remove("stash");
        let restore = operation["before"].clone();
        before["undo"].as_array_mut().ok_or("undo")?.push(operation);
        fs::write(
            undo_dir(&fixture).join("history.json"),
            serde_json::to_vec(&before)?,
        )?;
        write_version_1_restore(&fixture, "undo", &restore, &before, &after, phase)?;
        let (code, stdout, _) = fixture.sd_raw(&["doctor", "fix"]);
        assert!(stdout.contains("\"converted\":3"), "{stdout}");
        // An unfinished undo stays a problem until the user finishes it.
        assert_eq!(code, i32::from(phase == "prepared"), "{stdout}");
        if phase == "prepared" {
            fixture.write("tracked.txt", "mixed\r\n")?;
            assert_eq!(fixture.sd_raw(&["submit", "-d", "blocked"]).0, 1);
            fixture.sd_json(&["undo", &event])?;
        }
        assert_eq!(fixture.read("tracked.txt")?, "3\r\n", "{phase}");
        fixture.sd_json(&["redo", &event])?;
        assert_eq!(fixture.read("tracked.txt")?, "unsaved\r\n", "{phase}");
        fixture.sd_json(&["doctor"])?;
    }

    let fixture = upgrade_fixture()?;
    downgrade_to_version_1(&fixture)?;
    let before = undo_history(&fixture)?;
    let mut after = before.clone();
    let mut operation = after["redo"]
        .as_array_mut()
        .and_then(Vec::pop)
        .ok_or("undone operation")?;
    let event = operation["eventId"].as_str().ok_or("event")?.to_owned();
    let restore = operation
        .as_object_mut()
        .and_then(|operation| operation.remove("stash"))
        .ok_or("set-aside work")?;
    after["undo"].as_array_mut().ok_or("undo")?.push(operation);
    write_version_1_restore(&fixture, "redo", &restore, &before, &after, "prepared")?;
    let (code, stdout, _) = fixture.sd_raw(&["doctor", "fix"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains(&format!("sd redo {event}")), "{stdout}");
    assert_eq!(fixture.sd_raw(&["submit", "-d", "blocked"]).0, 1);
    fixture.sd_json(&["redo", &event])?;
    assert_eq!(fixture.read("tracked.txt")?, "unsaved\r\n");
    fixture.sd_json(&["doctor"])?;
    Ok(())
}

/// An undo or redo that stops after its first change must not block the repository for good. The
/// same command must finish it and keep every byte that was written in the meantime.
#[test]
fn p2_stopped_undo_and_redo_finish_when_the_command_runs_again() -> TestResult {
    for direction in ["undo", "redo"] {
        let fixture = GoldenFixture::new(&[("a.txt", "0\n")])?;
        fixture.sd_json(&["init"])?;
        fixture.write("a.txt", "1\n")?;
        fixture.write("added.txt", "added\n")?;
        fixture.sd_json(&["submit", "-d", "one"])?;
        let event = top_event(&fixture, "undo")?;
        if direction == "redo" {
            fixture.sd_json(&["undo", &event])?;
        }
        // Another Git program holds the index, so the restore fails after it started.
        let lock = fixture.root.join(".git/index.lock");
        fs::write(&lock, "")?;
        let (code, stdout, _) = fixture.sd_raw(&[direction, &event]);
        assert_eq!(code, 1, "{stdout}");
        let command = format!("sd {direction} {event}");
        assert!(stdout.contains(&command), "{stdout}");
        fs::remove_file(&lock)?;

        // The user changed a file after the stop.
        fixture.write("a.txt", "written later\n")?;
        let other = if direction == "undo" { "redo" } else { "undo" };
        for args in [
            vec!["submit", "-d", "blocked"],
            vec!["change", "new"],
            vec![other, event.as_str()],
            vec![direction, event.as_str(), "-n"],
        ] {
            let (code, stdout, _) = fixture.sd_raw(&args);
            assert_eq!(code, 1, "{args:?}: {stdout}");
            assert!(stdout.contains(&command), "{args:?}: {stdout}");
        }
        for args in [
            vec!["doctor"],
            vec!["doctor", "fix"],
            vec!["recovery", "scan"],
        ] {
            let (_, stdout, _) = fixture.sd_raw(&args);
            assert!(stdout.contains(&command), "{args:?}: {stdout}");
        }

        fixture.sd_json(&[direction, &event])?;
        // The state before a submit has the same content as opened files.
        let done = "1\n";
        assert_eq!(fixture.read("a.txt")?, done, "{direction}");
        assert_eq!(fixture.read("added.txt")?, "added\n");
        let history = undo_history(&fixture)?;
        let kept = history["stashes"][0]["stash"]["file"]
            .as_str()
            .ok_or("later work must be set aside")?;
        assert_eq!(
            image_payloads(&fixture, Path::new(kept))?["worktree/a.txt"],
            b"written later\n"
        );
        assert!(!undo_dir(&fixture).join("restore-transaction.json").exists());
        fixture.sd_json(&["doctor"])?;
        fixture.sd_json(&[other, &event])?;
        fixture.sd_json(&[direction, &event])?;
        assert_eq!(fixture.read("a.txt")?, done, "{direction}");
    }
    Ok(())
}

/// Undo and redo write the exact saved bytes, so a file can have LF where a checkout writes CRLF.
/// Such a file equals its commit. A false edit counts as new work and blocks the next redo.
#[test]
fn p2_restored_lf_file_is_unchanged_when_git_converts_line_endings() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "0\n"), ("b.txt", "0\n")])?;
    Repository::open(&fixture.root)?
        .config()?
        .set_str("core.autocrlf", "true")?;
    fixture.sd_json(&["init"])?;
    let mut events = Vec::new();
    for text in ["1\n", "2\n", "3\n"] {
        fixture.write("a.txt", text)?;
        fixture.sd_json(&["submit", "-d", text.trim()])?;
        events.push(top_event(&fixture, "undo")?);
    }
    for _ in 0..2 {
        for event in events.iter().rev() {
            fixture.sd_json(&["undo", event])?;
        }
        for event in &events {
            fixture.sd_json(&["redo", event])?;
        }
        assert_eq!(fixture.read("a.txt")?, "3\n");
        let status = fixture.sd_json(&["status"])?;
        assert_eq!(status["files"], serde_json::json!([]), "{status}");
        assert_eq!(status["diagnostics"], serde_json::json!([]), "{status}");
    }
    Ok(())
}

/// Status trusts the size and time in the index. When they are old, every status reads the file.
#[test]
fn p2_restored_files_have_their_size_and_time_in_the_index() -> TestResult {
    for setting in ["false", "true"] {
        let fixture = GoldenFixture::new(&[("a.txt", "0\n"), ("b.txt", "0\n")])?;
        Repository::open(&fixture.root)?
            .config()?
            .set_str("core.autocrlf", setting)?;
        fixture.sd_json(&["init"])?;
        let is_current = |path: &str| -> TestResult<bool> {
            let index = Repository::open(&fixture.root)?.index()?;
            let entry = index.get_path(Path::new(path), 0).ok_or("index entry")?;
            let metadata = fs::metadata(fixture.root.join(path))?;
            let time = metadata.modified()?.duration_since(std::time::UNIX_EPOCH)?;
            Ok(u64::from(entry.file_size) == metadata.len()
                && u64::try_from(entry.mtime.seconds())? == time.as_secs()
                && entry.mtime.nanoseconds() == time.subsec_nanos())
        };
        fixture.write("a.txt", "a longer edit\n")?;
        fs::remove_file(fixture.root.join("b.txt"))?;
        fixture.sd_json(&["revert", "-a"])?;
        assert!(is_current("a.txt")? && is_current("b.txt")?, "{setting}");
        assert_eq!(
            fixture.sd_json(&["status"])?["files"],
            serde_json::json!([])
        );

        // Undo of a submit writes a file with the same size as its commit.
        fixture.write("a.txt", "1\n")?;
        fixture.sd_json(&["submit", "-d", "one"])?;
        let event = top_event(&fixture, "undo")?;
        fixture.sd_json(&["undo", &event])?;
        fixture.sd_json(&["redo", &event])?;
        assert!(is_current("a.txt")?, "{setting}");
    }
    Ok(())
}

/// A new time on a file is not an edit, also when its checkout form differs from its commit.
#[test]
fn p2_assign_refuses_a_file_that_has_only_a_new_time() -> TestResult {
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let fixture = GoldenFixture::new(&[
        (
            ".gitattributes",
            "a.txt text working-tree-encoding=UTF-16LE eol=lf\n",
        ),
        ("a.txt", "old\n"),
    ])?;
    fixture.sd_json(&["init"])?;
    let path = fixture.root.join("a.txt");
    for (args, error) in [
        (
            &["assign", "-c", "work", "a.txt"][..],
            "file is not opened: a.txt",
        ),
        (&["assign", "-c", "work", "*.txt"][..], "*.txt"),
    ] {
        fs::write(&path, utf16("old\n"))?;
        assert_eq!(
            fixture.sd_json(&["status"])?["files"],
            serde_json::json!([])
        );
        let (code, stdout, _) = fixture.sd_raw(args);
        assert!(code != 0 && stdout.contains(error), "{args:?}: {stdout}");

        fs::write(&path, utf16("new\n"))?;
        let assigned = fixture.sd_json(args)?;
        assert_eq!(assigned[0]["path"], "a.txt", "{assigned}");
        assert_eq!(assigned[0]["cl"], "work", "{assigned}");
        fixture.sd_json(&["revert", "-a"])?;
    }
    Ok(())
}

fn unsubmit_refs(fixture: &GoldenFixture) -> TestResult<usize> {
    Ok(Repository::open(&fixture.root)?
        .references_glob("refs/sd/recovery/unsubmit/*")?
        .count())
}

#[test]
fn p2_unsubmit_can_be_undone_and_redone() -> TestResult {
    let fixture = GoldenFixture::new(&[("edit.txt", "0\n"), ("gone.txt", "gone\n")])?;
    fixture.sd_json(&["init"])?;
    let base = fixture.head_id()?;
    fixture.write("edit.txt", "1\r\n")?;
    fixture.write("new.txt", "new\n")?;
    fs::remove_file(fixture.root.join("gone.txt"))?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    let tip = fixture.head_id()?;

    let result = fixture.sd_json(&["unsubmit"])?;
    let event = top_event(&fixture, "undo")?;
    assert_eq!(result["operationId"], event.as_str(), "{result}");
    // The saved state protects the old tip now, so no ref stays behind for each unsubmit.
    assert_eq!(unsubmit_refs(&fixture)?, 0);
    let recovery = result["recoveryRef"].as_str().ok_or("recovery ref")?;
    let protected = Repository::open(&fixture.root)?
        .find_reference(recovery)?
        .target()
        .ok_or("recovery target")?;
    assert_eq!(protected.to_string(), tip.to_string());

    let require = |head: &str, opened: usize| -> TestResult {
        assert_eq!(fixture.head_id()?.to_string(), head);
        assert_eq!(fixture.read("edit.txt")?, "1\r\n");
        assert_eq!(fixture.read("new.txt")?, "new\n");
        assert!(!fixture.root.join("gone.txt").exists());
        let status = fixture.sd_json(&["status"])?;
        let files = status["files"].as_array().ok_or("files")?;
        assert_eq!(files.len(), opened, "{status}");
        Ok(())
    };
    require(&base.to_string(), 3)?;
    for _ in 0..2 {
        fixture.sd_json(&["undo", &event])?;
        require(&tip.to_string(), 0)?;
        fixture.sd_json(&["redo", &event])?;
        require(&base.to_string(), 3)?;
    }
    Ok(())
}

/// Redo of an unsubmit removes commits again, so it needs the same check as the first run.
#[test]
fn p2_redo_of_an_unsubmit_refuses_published_commits() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "0\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("a.txt", "1\n")?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    let tip = fixture.head_id()?.to_string();
    fixture.sd_json(&["unsubmit"])?;
    let event = top_event(&fixture, "undo")?;
    fixture.sd_json(&["undo", &event])?;
    let repository = Repository::open(&fixture.root)?;
    repository.reference(
        "refs/remotes/origin/main",
        git2::Oid::from_str(&tip)?,
        true,
        "published",
    )?;
    for args in [
        vec!["redo", event.as_str()],
        vec!["redo", event.as_str(), "-n"],
    ] {
        let (code, stdout, _) = fixture.sd_raw(&args);
        assert_eq!(code, 1, "{stdout}");
        assert!(stdout.contains("published"), "{stdout}");
        assert_eq!(fixture.head_id()?.to_string(), tip);
    }
    repository
        .find_reference("refs/remotes/origin/main")?
        .delete()?;
    fixture.sd_json(&["redo", &event])?;
    assert_ne!(fixture.head_id()?.to_string(), tip);
    Ok(())
}

/// Undo of a submit follows the rule of unsubmit: a published commit stays.
#[test]
fn p2_undo_of_a_submit_refuses_published_commits() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "0\n")])?;
    fixture.sd_json(&["init"])?;
    let repository = Repository::open(&fixture.root)?;
    fixture.write("a.txt", "1\n")?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    let one = top_event(&fixture, "undo")?;
    let published = fixture.head_id()?.to_string();
    fixture.write("a.txt", "2\n")?;
    fixture.sd_json(&["submit", "-d", "two"])?;
    let two = top_event(&fixture, "undo")?;
    let remote = "refs/remotes/origin/main";
    repository.reference(remote, git2::Oid::from_str(&published)?, true, "test")?;

    // The newer commit is local, so its undo still works.
    fixture.sd_json(&["undo", &two])?;
    assert_eq!(fixture.head_id()?.to_string(), published);
    for args in [vec!["undo", one.as_str()], vec!["undo", one.as_str(), "-n"]] {
        let (code, stdout, _) = fixture.sd_raw(&args);
        assert_eq!(code, 1, "{stdout}");
        assert!(stdout.contains("published"), "{stdout}");
        assert_eq!(fixture.head_id()?.to_string(), published);
        assert_eq!(fixture.read("a.txt")?, "2\n");
    }
    repository.find_reference(remote)?.delete()?;
    fixture.sd_json(&["undo", &one])?;
    assert_ne!(fixture.head_id()?.to_string(), published);
    Ok(())
}

/// A finished stream merge stays local until a command asks for a push. Before, `submit -p` ended
/// the merge and ignored `-p` without a message.
#[test]
fn p4_a_finished_stream_merge_is_published_only_by_a_push_request() -> TestResult {
    for (finish, publishes) in [
        (&["continue"][..], false),
        (&["merge", "continue"][..], false),
        (&["submit", "-d", "done"][..], false),
        (&["submit", "-p", "-d", "done"][..], true),
    ] {
        let fixture = GoldenFixture::new(&[("a.txt", "0\n")])?;
        let origin = fixture.root.with_extension("origin.git");
        let remote = Repository::init_bare(&origin)?;
        Repository::open(&fixture.root)?.remote("origin", origin.to_str().ok_or("origin path")?)?;
        fixture.sd_json(&["init"])?;
        fixture.sd_json(&["push"])?;
        fixture.sd_json(&["stream", "create", "feature"])?;
        fixture.sd_json(&["stream", "create", "topic"])?;
        fixture.sd_json(&["stream", "switch", "topic"])?;
        fixture.write("a.txt", "topic\n")?;
        fixture.sd_json(&["submit", "-d", "topic"])?;
        fixture.sd_json(&["stream", "switch", "feature"])?;
        fixture.write("a.txt", "feature\n")?;
        fixture.sd_json(&["submit", "-d", "feature"])?;
        fixture.sd_json(&["push", "feature"])?;
        let published = fixture.head_id()?;
        let (_, stopped, _) = fixture.sd_raw(&["merge", "topic"]);
        assert!(stopped.contains("conflict"), "{stopped}");
        fixture.write("a.txt", "both\n")?;
        fixture.sd_json(&["resolve", "a.txt"])?;

        let done = fixture.sd_json(finish)?;
        let head = fixture.head_id()?;
        let repository = Repository::open(&fixture.root)?;
        let commit = repository.head()?.peel_to_commit()?;
        assert_eq!(commit.parent_count(), 2, "{done}");
        let expected = if publishes { head } else { published };
        let tip = remote.refname_to_id("refs/heads/feature")?;
        assert_eq!(tip.to_string(), expected, "{done}");
        drop(remote);
        fs::remove_dir_all(&origin)?;
    }
    Ok(())
}

/// `abort` must leave a conflict also when no command can read its records. It keeps a backup.
#[test]
fn p4_abort_leaves_a_merge_with_unreadable_records() -> TestResult {
    leave_a_merge_with_unreadable_records("abort")
}

#[test]
fn p4_doctor_fix_leaves_a_merge_with_unreadable_records() -> TestResult {
    leave_a_merge_with_unreadable_records("doctor fix")
}

fn leave_a_merge_with_unreadable_records(command: &str) -> TestResult {
    for damage in [
        "old version",
        "damaged list",
        "missing list",
        "damaged merge",
        "moved head",
    ] {
        let fixture =
            GoldenFixture::new(&[("a.txt", "0\n"), ("b.txt", "0\n"), ("own.txt", "0\n")])?;
        fixture.sd_json(&["init"])?;
        fixture.sd_json(&["stream", "create", "feature"])?;
        fixture.sd_json(&["stream", "create", "topic"])?;
        fixture.sd_json(&["stream", "switch", "topic"])?;
        fixture.write("a.txt", "topic\n")?;
        fixture.write("b.txt", "topic\n")?;
        fixture.sd_json(&["submit", "-d", "topic"])?;
        fixture.sd_json(&["stream", "switch", "feature"])?;
        fixture.write("a.txt", "feature\n")?;
        fixture.sd_json(&["submit", "-d", "feature"])?;
        fixture.sd_raw(&["merge", "topic"]);
        fixture.write("a.txt", "half resolved\n")?;
        fixture.write("own.txt", "my edit\n")?;

        let records = fs::read_dir(fixture.root.join(".sd/worktrees"))?
            .next()
            .ok_or("worktree state")??
            .path();
        let list = records.join("conflicts.json");
        let merge = records.join("merge-transaction.json");
        let rename = |path: &Path, from: &str, to: &str| -> TestResult {
            let text = fs::read_to_string(path)?;
            assert!(text.contains(from), "{text}");
            Ok(fs::write(path, text.replace(from, to))?)
        };
        match damage {
            "old version" => {
                rename(&merge, "mineCommit", "currentCommit")?;
                rename(&list, "\"mine\"", "\"left\"")?;
            }
            "damaged list" => fs::write(&list, "{")?,
            "missing list" => fs::remove_file(&list)?,
            "damaged merge" => fs::write(&merge, "{")?,
            _ => {
                let mut record: Value = serde_json::from_str(&fs::read_to_string(&merge)?)?;
                record["mineCommit"] = json!("a".repeat(40));
                fs::write(&merge, record.to_string())?;
                fs::write(&list, "{")?;
            }
        }
        let (_, doctor, _) = fixture.sd_raw(&["doctor"]);
        assert!(doctor.contains("run `sd doctor fix`"), "{damage}: {doctor}");

        let aborted = if command == "abort" {
            fixture.sd_json(&["abort"])?
        } else {
            // Both commands use one implementation. The report of doctor names the same backup.
            let fixed = fixture.sd_json(&["doctor", "fix"])?;
            let detail = fixed[0]["detail"].as_str().ok_or("detail")?;
            let backup = detail.rsplit(" in ").next().ok_or("backup")?;
            let changed = !matches!(damage, "damaged merge" | "moved head");
            let list = |present: bool, names: Value| if present { names } else { json!([]) };
            json!([{
                "backup": backup,
                "restored": list(changed, json!(["a.txt", "b.txt"])),
                "check": list(!changed, json!(["a.txt", "b.txt", "own.txt"])),
            }])
        };
        let receipt = &aborted[0];
        let backup = Path::new(
            receipt["backup"]
                .as_str()
                .unwrap_or_else(|| panic!("{damage}: {aborted}")),
        );
        assert!(
            backup.join("records/merge-transaction.json").is_file(),
            "{aborted}"
        );
        assert_eq!(fixture.read("own.txt")?, "my edit\n", "{damage}");
        if matches!(damage, "damaged merge" | "moved head") {
            assert_eq!(receipt["restored"], json!([]), "{damage}: {aborted}");
            assert_eq!(
                receipt["check"],
                json!(["a.txt", "b.txt", "own.txt"]),
                "{damage}"
            );
            assert_eq!(fixture.read("a.txt")?, "half resolved\n", "{damage}");
        } else {
            assert_eq!(
                receipt["restored"],
                json!(["a.txt", "b.txt"]),
                "{damage}: {aborted}"
            );
            assert_eq!(receipt["check"], json!([]), "{damage}");
            assert_eq!(fixture.read("a.txt")?, "feature\n", "{damage}");
            assert_eq!(fixture.read("b.txt")?, "0\n", "{damage}");
            let saved = fs::read_to_string(backup.join("files/a.txt"))?;
            assert_eq!(saved, "half resolved\n", "{damage}");
        }
        fixture.sd_json(&["status"])?;
        assert_eq!(fixture.sd_json(&["conflicts"])?, json!([]), "{damage}");
        let (_, doctor, _) = fixture.sd_raw(&["doctor"]);
        for name in ["persistent-state-schema", "repo-sd-structure"] {
            assert!(
                !doctor.contains(&format!("\"name\":\"{name}\"")),
                "{doctor}"
            );
        }
        assert!(backup.join("records").is_dir());
        fixture.sd_json(&["submit", "-d", "after"])?;
    }
    Ok(())
}

/// A repository that is empty at init has no first commit to record.
#[test]
fn p1_doctor_accepts_the_first_submit_of_an_empty_repository() -> TestResult {
    let fixture = GoldenFixture::new(&[])?;
    fs::remove_dir_all(fixture.root.join(".git"))?;
    let repository = Repository::init(&fixture.root)?;
    let mut config = repository.config()?;
    config.set_str("user.name", "Soda Oracle")?;
    config.set_str("user.email", "oracle@example.invalid")?;
    fixture.sd_json(&["init"])?;
    fixture.write("a.txt", "1\n")?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    assert_eq!(fixture.sd_json(&["doctor"])?, serde_json::json!([]));

    // The next change records it, and a wrong value is still a problem.
    fixture.write("a.txt", "2\n")?;
    fixture.sd_json(&["submit", "-d", "two"])?;
    let path = fixture.root.join(".sd/meta.json");
    let mut meta: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    assert!(meta["firstCommitSha"].is_string(), "{meta}");
    meta["firstCommitSha"] = "0".repeat(40).into();
    fs::write(&path, serde_json::to_string_pretty(&meta)?)?;
    let (_, stdout, _) = fixture.sd_raw(&["doctor"]);
    assert!(stdout.contains("firstCommitSha"), "{stdout}");
    Ok(())
}

/// Line endings that differ from the checkout form are not local work.
#[test]
fn p6_shelf_restore_ignores_line_endings_of_unchanged_files() -> TestResult {
    let base = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let fixture = GoldenFixture::new(&[("a.txt", base), ("gone.txt", "g\n")])?;
    fixture.sd_json(&["init"])?;
    let repository = Repository::open(&fixture.root)?;
    repository.config()?.set_bool("core.autocrlf", true)?;
    fixture.write("a.txt", &base.replace('9', "nine"))?;
    fs::remove_file(fixture.root.join("gone.txt"))?;
    let saved = fixture.sd_json(&["shelf", "save"])?;
    let shelf = saved[0]["id"].as_str().ok_or("shelf id")?;

    // Git treats these LF files as unchanged, although a checkout would write CRLF.
    fixture.write("a.txt", base)?;
    fixture.write("gone.txt", "g\n")?;
    fixture.sd_json(&["shelf", "restore", shelf, "-p"])?;
    assert_eq!(fixture.read("a.txt")?, base.replace('9', "nine"));
    assert!(!fixture.root.join("gone.txt").exists());
    fixture.sd_json(&["revert", "-a"])?;

    // The shelf has LF and the checkout form has CRLF. Only changed lines may count in a merge.
    fixture.write("a.txt", &base.replace('1', "one"))?;
    fixture.sd_json(&["submit", "-d", "first line"])?;
    fixture.sd_json(&["shelf", "restore", shelf])?;
    let merged = fixture.read("a.txt")?.replace("\r\n", "\n");
    assert_eq!(merged, base.replace('1', "one").replace('9', "nine"));

    // Real local work is still protected.
    let saved = fixture.sd_json(&["shelf", "save"])?;
    let shelf = saved[0]["id"].as_str().ok_or("shelf id")?;
    fixture.write("a.txt", "local work\n")?;
    let (code, stdout, _) = fixture.sd_raw(&["shelf", "restore", shelf]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(fixture.read("a.txt")?, "local work\n");
    Ok(())
}

/// A new submit after an undo ends the redo steps, so redo cannot bring the set-aside work back.
#[test]
fn p6_set_aside_work_becomes_a_shelf_and_can_be_restored() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "0\n"), ("b.txt", "b\n"), ("gone.txt", "g\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("a.txt", "1\n")?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    let event = top_event(&fixture, "undo")?;
    fixture.write("b.txt", "later work\n")?;
    fixture.write("new.txt", "new work\n")?;
    fs::remove_file(fixture.root.join("gone.txt"))?;
    fixture.sd_json(&["undo", &event])?;
    assert_eq!(fixture.read("b.txt")?, "b\n");
    // Redo can still bring the work back here, so the scan does not list it.
    let scan = fixture.sd_json(&["recovery", "scan"])?;
    assert_eq!(scan["setAside"], serde_json::json!([]), "{scan}");
    fixture.sd_json(&["submit", "-d", "other"])?;

    let scan = fixture.sd_json(&["recovery", "scan"])?;
    let entry = &scan["setAside"][0];
    assert_eq!(entry["fileCount"], 3, "{scan}");
    assert_eq!(scan["count"], 1, "{scan}");
    let id = entry["eventId"].as_str().ok_or("event id")?;
    assert_eq!(entry["recoveryCommand"], format!("sd recovery shelve {id}"));

    let head = fixture.head_id()?;
    let shelved = fixture.sd_json(&["recovery", "shelve", id])?;
    assert_eq!(shelved[0]["fileCount"], 3, "{shelved}");
    assert_eq!(fixture.head_id()?, head);
    assert_eq!(fixture.read("b.txt")?, "b\n");
    let scan = fixture.sd_json(&["recovery", "scan"])?;
    assert_eq!(scan["setAside"], serde_json::json!([]), "{scan}");
    let (code, stdout, _) = fixture.sd_raw(&["recovery", "shelve", id]);
    assert_eq!(code, 1, "{stdout}");

    let shelf = shelved[0]["id"].as_str().ok_or("shelf id")?;
    fixture.sd_json(&["shelf", "restore", shelf])?;
    assert_eq!(fixture.read("b.txt")?.replace("\r\n", "\n"), "later work\n");
    assert_eq!(fixture.read("new.txt")?.replace("\r\n", "\n"), "new work\n");
    assert!(!fixture.root.join("gone.txt").exists());
    Ok(())
}

/// The state from before the first change is saved first, so a repeated run stays undoable.
#[test]
fn p2_stopped_unsubmit_can_be_undone_after_it_finishes() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "0\n")])?;
    fixture.sd_json(&["init"])?;
    let base = fixture.head_id()?.to_string();
    fixture.write("a.txt", "1\n")?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    let tip = fixture.head_id()?.to_string();
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, "")?;
    let (code, stdout, _) = fixture.sd_raw(&["unsubmit"]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(
        fixture.head_id()?.to_string(),
        base,
        "stopped after the ref moved"
    );
    fs::remove_file(&lock)?;
    // Doctor must keep the saved state of the unfinished command.
    fixture.sd_raw(&["doctor", "fix"]);
    fixture.sd_json(&["unsubmit"])?;
    assert_eq!(unsubmit_refs(&fixture)?, 0);
    let event = top_event(&fixture, "undo")?;
    fixture.sd_json(&["undo", &event])?;
    assert_eq!(fixture.head_id()?.to_string(), tip);
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["files"], serde_json::json!([]), "{status}");
    Ok(())
}

/// Undo takes kept files away while it moves HEAD. A stop at that moment must not lose them.
#[test]
fn p2_stopped_undo_keeps_files_that_are_no_longer_tracked() -> TestResult {
    let fixture = GoldenFixture::new(&[("kept.log", "tracked\n")])?;
    fixture.write(".gitignore", "kept.log\n")?;
    fixture.sd_json(&["init"])?;
    fixture.sd_json(&["remove", "-u", "kept.log"])?;
    fixture.write("kept.log", "local work\n")?;
    fixture.sd_json(&["submit", "-d", "untrack"])?;
    let event = top_event(&fixture, "undo")?;
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, "")?;
    assert_eq!(fixture.sd_raw(&["undo", &event]).0, 1);
    fs::remove_file(&lock)?;
    fs::remove_file(fixture.root.join("kept.log"))?;
    fixture.sd_json(&["undo", &event])?;
    assert_eq!(fixture.read("kept.log")?, "local work\n");
    assert!(!undo_dir(&fixture).join("restore-kept").exists());
    Ok(())
}

/// Undo must check all saved data before it changes a file or a ref.
#[test]
fn p2_undo_refuses_damaged_saved_data_without_changes() -> TestResult {
    let fixture = GoldenFixture::new(&[("a.txt", "a\n"), ("b.txt", "b\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("a.txt", "a edit\n")?;
    fixture.write("b.txt", "b edit\n")?;
    fixture.sd_json(&["revert", "a.txt", "b.txt"])?;
    let event = top_event(&fixture, "undo")?;
    let image = undo_dir(&fixture).join(format!("snapshots/{event}-before"));
    let good = fs::read(&image)?;
    let payloads = image_payloads(&fixture, &image)?;
    assert_eq!(payloads["worktree/a.txt"], b"a edit\n");
    let position = good
        .windows(7)
        .rposition(|bytes| bytes == b"b edit\n")
        .ok_or("uncommitted bytes must be in the image")?;
    let mut damaged = good.clone();
    damaged[position] = b'X';
    fs::write(&image, &damaged)?;
    let head = fixture.head_id()?;
    let (code, stdout, _) = fixture.sd_raw(&["undo", &event]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(
        (fixture.read("a.txt")?, fixture.read("b.txt")?),
        ("a\n".into(), "b\n".into())
    );
    assert_eq!(fixture.head_id()?, head);
    // The refusal must not block other commands.
    fixture.sd_json(&["change", "after-refusal"])?;
    assert_eq!(fixture.sd_raw(&["doctor"]).0, 1);

    fs::write(&image, good)?;
    fixture.sd_json(&["undo", &event])?;
    assert_eq!(fixture.read("a.txt")?, "a edit\n");
    assert_eq!(fixture.read("b.txt")?, "b edit\n");
    Ok(())
}

/// A saved operation reuses Git objects, so a ref must protect its commit while it exists.
#[test]
fn p2_saved_operations_protect_their_commits_and_previews_add_no_refs() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "base\n")])?;
    let refs = || -> TestResult<Vec<String>> {
        let repository = Repository::open(&fixture.root)?;
        let mut names = Vec::new();
        for reference in repository.references_glob("refs/sd/ops/*")? {
            names.push(String::from_utf8(reference?.name_bytes().to_vec())?);
        }
        names.sort();
        Ok(names)
    };
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "submitted\n")?;
    fixture.sd_json(&["submit", "-d", "submitted"])?;
    let event = top_event(&fixture, "undo")?;
    let saved = refs()?;
    let expected = format!("refs/sd/ops/{event}-after");
    assert_eq!(saved, [expected.as_str()]);
    fixture.sd_json(&["undo", &event, "-n"])?;
    assert_eq!(refs()?, saved, "a preview must not add refs");

    Repository::open(&fixture.root)?
        .find_reference(&expected)?
        .delete()?;
    assert_eq!(fixture.sd_raw(&["doctor"]).0, 1);
    fixture.sd_json(&["doctor", "fix"])?;
    assert_eq!(refs()?, saved, "doctor fix must restore the ref");
    fixture.sd_json(&["doctor"])?;
    Ok(())
}

/// Refs in the repository must not outlive the workspace that uses them.
#[test]
fn p1_uninit_removes_the_refs_of_saved_operations() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "base\n")])?;
    fixture.sd_json(&["init"])?;
    fixture.write("tracked.txt", "submitted\n")?;
    fixture.sd_json(&["submit", "-d", "submitted"])?;
    let count = || -> TestResult<usize> {
        let repository = Repository::open(&fixture.root)?;
        let count = repository.references_glob("refs/sd/ops/*")?.count();
        Ok(count)
    };
    assert_eq!(count()?, 1);
    fixture.sd_json(&["uninit"])?;
    assert_eq!(count()?, 0);
    Ok(())
}

/// Keeps only the objects that refs, HEAD, and the index reach. A real collection also keeps
/// reflog entries and recent objects, so this is stricter.
fn collect_unreachable_objects(root: &Path) -> TestResult {
    let objects = root.join(".git").join("objects");
    let kept = root.join(".git").join("kept-objects");
    {
        let repository = Repository::open(root)?;
        let mut walk = repository.revwalk()?;
        walk.push_glob("refs/*")?;
        walk.push_head()?;
        let mut pack = repository.packbuilder()?;
        for commit in walk {
            pack.insert_commit(commit?)?;
        }
        for entry in repository.index()?.iter() {
            if repository.find_blob(entry.id).is_ok() {
                pack.insert_object(entry.id, None)?;
            }
        }
        fs::create_dir_all(kept.join("pack"))?;
        pack.write(&kept.join("pack"), 0)?;
    }
    fs::remove_dir_all(&objects)?;
    fs::rename(kept, objects)?;
    Ok(())
}

/// Undo and redo must survive the removal of every object that no ref protects.
#[test]
fn p2_undo_and_redo_restore_exact_bytes_after_garbage_collection() -> TestResult {
    let fixture = GoldenFixture::new(&[("tracked.txt", "0\n"), ("filtered.dat", "body")])?;
    fixture.sd_json(&["init"])?;
    {
        let prefix = crate::support::filter_fixture::checkout_filter_command_prefix();
        let mut config = Repository::open(&fixture.root)?.config()?;
        config.set_str("filter.owned.clean", &format!("{prefix} clean"))?;
        config.set_str("filter.owned.smudge", &format!("{prefix} smudge"))?;
        config.set_bool("filter.owned.required", true)?;
    }
    let state = || -> TestResult<(String, Vec<u8>, Option<Vec<u8>>)> {
        Ok((
            fixture.head_id()?,
            fs::read(fixture.root.join("tracked.txt"))?,
            fs::read(fixture.root.join("filtered.dat")).ok(),
        ))
    };
    let mut states = vec![state()?];
    fixture.write(".gitattributes", "*.txt text\n*.dat filter=owned\n")?;
    fixture.write("filtered.dat", "WORK:first")?;
    fixture.write("tracked.txt", "1\r\n")?;
    fixture.sd_json(&["submit", "-d", "one"])?;
    // Reword replaces the commit of the first submit, so no branch holds it any more.
    let mut step = |args: &[&str]| -> TestResult {
        fixture.sd_json(args)?;
        states.push(state()?);
        Ok(())
    };
    step(&["reword", "-d", "one again"])?;
    fixture.write("tracked.txt", "2\r\n")?;
    fixture.write("filtered.dat", "WORK:second")?;
    step(&["submit", "-d", "two"])?;
    fs::remove_file(fixture.root.join("filtered.dat"))?;
    step(&["submit", "-d", "delete only"])?;
    let count = states.len() - 1;
    // Undo and redo keep pending edits, so these bytes are not the bytes of each commit.
    type Files = (&'static [u8], Option<&'static [u8]>);
    let after_undo: [Files; 3] = [
        (b"1\r\n", Some(b"WORK:first")),
        (b"2\r\n", Some(b"WORK:second")),
        (b"2\r\n", None),
    ];
    let after_redo: [Files; 3] = [
        (b"2\r\n", Some(b"WORK:second")),
        (b"2\r\n", None),
        (b"2\r\n", None),
    ];
    for round in 0..2 {
        for (index, expected) in states.iter().enumerate().take(count).rev() {
            collect_unreachable_objects(&fixture.root)?;
            let event = top_event(&fixture, "undo")?;
            fixture
                .sd_json(&["undo", &event])
                .map_err(|error| format!("round {round}, undo to {index}: {error}"))?;
            let expected = (
                expected.0.clone(),
                after_undo[index].0.to_vec(),
                after_undo[index].1.map(<[u8]>::to_vec),
            );
            assert_eq!(state()?, expected, "round {round}, undo to {index}");
        }
        for (index, expected) in states.iter().enumerate().skip(1) {
            collect_unreachable_objects(&fixture.root)?;
            let event = top_event(&fixture, "redo")?;
            fixture
                .sd_json(&["redo", &event])
                .map_err(|error| format!("round {round}, redo to {index}: {error}"))?;
            let expected = (
                expected.0.clone(),
                after_redo[index - 1].0.to_vec(),
                after_redo[index - 1].1.map(<[u8]>::to_vec),
            );
            assert_eq!(state()?, expected, "round {round}, redo to {index}");
        }
    }
    // Undo of a revert restores the exact uncommitted bytes.
    fixture.write("tracked.txt", "edited\r\nmixed\n")?;
    fixture.sd_json(&["revert", "tracked.txt"])?;
    assert_ne!(
        fs::read(fixture.root.join("tracked.txt"))?,
        b"edited\r\nmixed\n"
    );
    collect_unreachable_objects(&fixture.root)?;
    let event = top_event(&fixture, "undo")?;
    fixture.sd_json(&["undo", &event])?;
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt"))?,
        b"edited\r\nmixed\n"
    );
    Ok(())
}

/// Undo of the first submit returns to a branch without commits and keeps every file.
#[test]
fn p2_undo_and_redo_work_for_the_first_commit_of_a_repository() -> TestResult {
    let fixture = GoldenFixture::new(&[])?;
    let repository = Repository::open(&fixture.root)?;
    repository.find_reference("refs/heads/main")?.delete()?;
    fixture.sd_json(&["init"])?;

    // An operation that starts and ends without a commit.
    fixture.write("first.txt", "edited\r\n")?;
    fixture.sd_json(&["change", "work"])?;
    fixture.sd_json(&["assign", "-c", "work", "first.txt"])?;
    let (code, stdout, _) = fixture.sd_raw(&["remove", "first.txt"]);
    assert_ne!(code, 0);
    assert!(
        stdout.contains("no tracked file matches 'first.txt'"),
        "{stdout}"
    );
    for args in [&["diff"][..], &["diff", "first.txt"][..]] {
        let diff = fixture.sd_json(args)?;
        assert!(diff[0]["head"].is_null(), "{diff}");
        assert_eq!(diff[1]["action"], "add", "{diff}");
        assert_eq!(diff[1]["additions"], 1, "{diff}");
    }
    fixture.sd_json(&["revert", "first.txt"])?;
    assert!(!fixture.root.join("first.txt").exists());
    let event = top_event(&fixture, "undo")?;
    fixture.sd_json(&["undo", &event])?;
    assert_eq!(fixture.read("first.txt")?, "edited\r\n");

    fixture.write("dir/second.txt", "second\n")?;
    fixture.sd_json(&["assign", "-c", "work", "dir/second.txt"])?;
    fixture.write("other.txt", "not submitted\n")?;
    let pending = fixture.sd_json(&["status"])?["files"].clone();
    fixture.sd_json(&["submit", "-c", "work", "-d", "first"])?;
    let commit = fixture.head_id()?;

    for round in 0..2 {
        let event = top_event(&fixture, "undo")?;
        fixture.sd_json(&["undo", &event])?;
        assert!(
            repository.head().is_err(),
            "round {round}: a commit is left"
        );
        assert_eq!(
            repository.find_reference("HEAD")?.symbolic_target()?,
            Some("refs/heads/main")
        );
        let mut index = repository.index()?;
        index.read(true)?;
        assert_eq!(index.len(), 0, "round {round}");
        assert_eq!(fixture.read("first.txt")?, "edited\r\n");
        assert_eq!(fixture.read("dir/second.txt")?, "second\n");
        assert_eq!(fixture.read("other.txt")?, "not submitted\n");
        assert_eq!(fixture.sd_json(&["status"])?["files"], pending);

        let event = top_event(&fixture, "redo")?;
        fixture.sd_json(&["redo", &event])?;
        assert_eq!(fixture.head_id()?, commit, "round {round}");
        assert_eq!(fixture.read("first.txt")?, "edited\r\n");
        assert_eq!(fixture.read("dir/second.txt")?, "second\n");
        assert_eq!(fixture.read("other.txt")?, "not submitted\n");
    }
    fixture.sd_json(&["doctor"])?;
    Ok(())
}

/// A submit saves the state that it produced, and redo returns to exactly that state.
#[test]
fn p2_redo_of_a_submitted_add_keeps_the_file() -> TestResult {
    for other_pending in [false, true] {
        let fixture = GoldenFixture::new(&[("tracked.txt", "base\n")])?;
        fixture.sd_json(&["init"])?;
        fixture.write("Dir/New.txt", "new\n")?;
        fixture.sd_json(&["change", "work"])?;
        fixture.sd_json(&["assign", "-c", "work", "Dir/New.txt"])?;
        if other_pending {
            fixture.write("other.txt", "not submitted\n")?;
        }
        fixture.sd_json(&["submit", "-c", "work", "-d", "add"])?;
        let commit = fixture.head_id()?;
        let event = top_event(&fixture, "undo")?;
        let saved = Repository::open(&fixture.root)?
            .find_reference(&format!("refs/sd/ops/{event}-after"))?
            .target();
        assert_eq!(saved.map(|id| id.to_string()), Some(commit.clone()));
        let submitted = fixture.sd_json(&["status"])?["files"].clone();

        for round in 0..2 {
            let undone = fixture.sd_json(&["undo", &event])?;
            if !other_pending {
                assert!(undone["stashedWorkspaceChanges"].is_null(), "{undone}");
            }
            assert_ne!(fixture.head_id()?, commit);
            assert_eq!(fixture.read("Dir/New.txt")?, "new\n");
            fixture.sd_json(&["redo", &event])?;
            assert_eq!(fixture.head_id()?, commit);
            assert_eq!(fixture.read("Dir/New.txt")?, "new\n", "round {round}");
            assert_eq!(fixture.sd_json(&["status"])?["files"], submitted);
        }
    }
    Ok(())
}

/// A file that differs only by the configured line endings is not an edit.
#[test]
fn p1_status_honors_the_autocrlf_setting() -> TestResult {
    for (setting, attributes, content, edited) in [
        ("true", None, "a\r\nb\r\n", false),
        ("input", None, "a\r\nb\r\n", false),
        ("true", None, "a\r\nc\r\n", true),
        ("false", None, "a\r\nb\r\n", true),
        // -text turns the conversion off.
        ("true", Some("*.txt -text\n"), "a\r\nb\r\n", true),
    ] {
        let mut files = vec![("file.txt", "a\nb\n")];
        files.extend(attributes.map(|text| (".gitattributes", text)));
        let fixture = GoldenFixture::new(&files)?;
        Repository::open(&fixture.root)?
            .config()?
            .set_str("core.autocrlf", setting)?;
        fixture.sd_json(&["init"])?;
        fixture.write("file.txt", content)?;
        let status = fixture.sd_json(&["status"])?;
        let expected = usize::from(edited);
        assert_eq!(
            status["files"].as_array().map(Vec::len),
            Some(expected),
            "autocrlf={setting} {attributes:?} {content:?}: {status}"
        );
    }
    Ok(())
}
