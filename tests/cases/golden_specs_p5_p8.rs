use crate::support::folder_image::FolderImage;
use crate::support::native_cli::run_in_process_cli;
use crate::support::oracle::{
    assert_calibration_fails, diff_tree_digests, explore_bfs, run_history, snapshot_tree_digests,
    Law, LawViolation, OracleDriver, ReachabilityTracker, StateMachine, WriteEvent,
};
use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::error::Error;
use std::fmt::Display;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zip::ZipArchive;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

/// Provides a seeded Git repository and isolated profile for real `sd` oracle replay.
struct OracleFixture {
    base: PathBuf,
    root: PathBuf,
    origin: PathBuf,
    home: PathBuf,
}

impl OracleFixture {
    fn new(label: &str) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("soda-golden-{label}-{}", Uuid::new_v4()));
        let root = base.join("repo");
        let origin = base.join("origin.git");
        let home = base.join("home");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), b"")?;
        fs::write(home.join(".gitconfig"), b"")?;

        let repository =
            Repository::init_opts(&root, RepositoryInitOptions::new().initial_head("main"))?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Soda Oracle")?;
            config.set_str("user.email", "oracle@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }
        fs::write(root.join("tracked.txt"), b"base\n")?;
        let mut index = repository.index()?;
        index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::new(
            "Soda Oracle",
            "oracle@example.invalid",
            &Time::new(1_700_000_000, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "seed oracle repository",
            &tree,
            &[],
        )?;
        drop(tree);
        drop(index);
        drop(repository);

        git2::build::RepoBuilder::new().bare(true).clone(
            root.to_str().ok_or("UTF-8 fixture repository path")?,
            &origin,
        )?;
        {
            let repository = Repository::open(&root)?;
            repository.remote("origin", origin.to_str().ok_or("UTF-8 bare remote path")?)?;
        }

        let fixture = Self {
            base,
            root,
            origin,
            home,
        };
        let (code, stdout, stderr) = run_in_process_cli(&fixture.root, &fixture.home, ["init"]);
        if code != 0 {
            return Err(
                format!("seed init failed: code={code}\nstdout={stdout}\nstderr={stderr}").into(),
            );
        }
        let envelope: Value = serde_json::from_str(&stdout)?;
        if envelope["ok"] != true {
            return Err(format!("seed init returned unsuccessful envelope: {envelope}").into());
        }
        Ok(fixture)
    }

    fn raw(&self, args: &[&str]) -> (i32, String, String) {
        run_in_process_cli(&self.root, &self.home, args.iter().copied())
    }
}

impl Drop for OracleFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn write_path(event: &WriteEvent) -> &Path {
    match event {
        WriteEvent::Created(path) | WriteEvent::Modified(path) | WriteEvent::Deleted(path) => {
            Path::new(path)
        }
    }
}

fn violation(law_id: &str, detail: impl Display) -> LawViolation {
    LawViolation {
        law_id: law_id.to_owned(),
        detail: detail.to_string(),
        step_index: 0,
    }
}

fn require(law_id: &str, holds: bool, detail: impl Display) -> Result<(), LawViolation> {
    if holds {
        Ok(())
    } else {
        Err(violation(law_id, detail))
    }
}

fn require_write(
    law_id: &str,
    writes: &[WriteEvent],
    expected: WriteEvent,
) -> Result<(), LawViolation> {
    require(
        law_id,
        writes.iter().any(|event| {
            std::mem::discriminant(event) == std::mem::discriminant(&expected)
                && write_path(event) == write_path(&expected)
        }),
        format_args!("expected {expected:?}; observed {writes:?}"),
    )
}

fn require_clean_worktree(law_id: &str, writes: &[WriteEvent]) -> Result<(), LawViolation> {
    for event in writes {
        let path = write_path(event);
        require(
            law_id,
            path.starts_with(".sd") || path.starts_with(".git"),
            format_args!("unexpected worktree write: {event:?}"),
        )?;
    }
    Ok(())
}

fn law(id: &str, path_id: &str, statement: &str, authority: &str, limits: &[&str]) -> Law {
    Law {
        id: id.to_owned(),
        path_id: path_id.to_owned(),
        statement: statement.to_owned(),
        authority: authority.to_owned(),
        limits: limits.iter().map(|limit| (*limit).to_owned()).collect(),
    }
}

mod p5 {
    use super::*;

    const LAW_SCHEMA: &str = "P5-STREAM-SCHEMA";
    const LAW_PENDING: &str = "P5-PENDING-GUARD";
    const LAW_REMOTE: &str = "P5-REMOTE-SYNC";
    const LAW_CLONE_HEAD: &str = "P5-CLONE-DEFAULT-HEAD";
    const STREAMS: &str = ".sd/streams.json";
    const WORK_REF: &str = "refs/sd/streams/p5-work";
    const WORK_REF_FILE: &str = ".git/refs/sd/streams/p5-work";
    const REMOTE_REF: &str = "refs/heads/main";
    const PENDING_BYTES: &[u8] = b"p5-pending\n";
    const INCOMING_BYTES: &[u8] = b"p5-incoming\n";

    /// Returns executable laws for P5 stream and remote synchronization.
    pub fn laws() -> Vec<Law> {
        vec![
            law(
                LAW_SCHEMA,
                "P5",
                "streams.json remains schemaVersion 4 and records createdAt values.",
                "src/state/workspace.rs and src/workflows/remote_sync/mod.rs",
                &[
                    "bounded named stream state",
                    "default stream must remain valid",
                ],
            ),
            law(
                LAW_PENDING,
                "P5",
                "stream switching preserves or guards pending work.",
                "src/workflows/remote_sync/mod.rs",
                &[
                    "switch, bind, and unbind operations",
                    "pending bytes must not be silently lost",
                ],
            ),
            law(
                LAW_REMOTE,
                "P5",
                "a successful push advances the bound local bare remote ref.",
                "src/git/git_engine/remotes.rs",
                &[
                    "single local bare origin",
                    "local ref and binding stay consistent",
                ],
            ),
            law(
                LAW_CLONE_HEAD,
                "P5",
                "default clone fetches the advertised default branch via a qualified refs/heads/* refspec rather than DWIM-expanding bare HEAD.",
                "src/git/git_engine/remotes.rs",
                &[
                    "single-branch default clone over smart transport",
                    "colliding refs/heads/HEAD, refs/tags/HEAD, and refs/HEAD must not hijack default checkout",
                ],
            ),
        ]
    }

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    pub struct P5State {
        stream: u8,
        streams_created: u8,
        pending: bool,
        pending_bytes: Option<&'static [u8]>,
        bound: bool,
        local_tip: u64,
        remote_tip: u64,
    }

    impl P5State {
        fn initial() -> Self {
            Self {
                stream: 0,
                streams_created: 0,
                pending: false,
                pending_bytes: None,
                bound: false,
                local_tip: 1,
                remote_tip: 1,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum P5Action {
        Create,
        List,
        SwitchDefault,
        SwitchWork,
        SetPending,
        Bind,
        Unbind,
        Submit,
        Push,
        Pull,
        DeleteWork,
    }

    /// Supplies an independent bounded P5 stream state machine.
    pub struct P5Model {
        broken: bool,
    }

    impl StateMachine for P5Model {
        type State = P5State;
        type Action = P5Action;

        fn initial_states(&self) -> Vec<Self::State> {
            vec![P5State::initial()]
        }

        fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
            let mut actions = vec![P5Action::List];
            if state.streams_created == 0 {
                actions.push(P5Action::Create);
            } else {
                if state.stream == 1 {
                    if !state.pending || state.local_tip == 1 {
                        actions.push(P5Action::SwitchDefault);
                    }
                    actions.extend([P5Action::Bind, P5Action::Unbind]);
                    if state.bound && !state.pending {
                        actions.extend([P5Action::Push, P5Action::Pull]);
                    }
                } else {
                    if !state.pending || state.local_tip == 1 {
                        actions.push(P5Action::SwitchWork);
                    }
                    if !state.pending {
                        actions.push(P5Action::DeleteWork);
                    }
                }
            }
            if !state.pending {
                actions.push(P5Action::SetPending);
            } else if state.stream == 1 {
                actions.push(P5Action::Submit);
            }
            actions
        }

        fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
            let mut next = state.clone();
            match action {
                P5Action::Create => {
                    next.streams_created = 1;
                    next.stream = 1;
                    next.local_tip = 1;
                }
                P5Action::List => {}
                P5Action::SwitchDefault | P5Action::SwitchWork => {
                    next.stream = u8::from(*action == P5Action::SwitchWork);
                    if self.broken {
                        next.pending_bytes = None;
                    }
                }
                P5Action::SetPending => {
                    next.pending = true;
                    next.pending_bytes = Some(PENDING_BYTES);
                }
                P5Action::Bind => next.bound = true,
                P5Action::Unbind => next.bound = false,
                P5Action::Submit => {
                    next.pending = false;
                    next.pending_bytes = None;
                    next.local_tip = next.local_tip.saturating_add(1);
                }
                P5Action::Push if next.bound => next.remote_tip = next.local_tip,
                P5Action::Pull if next.bound => {
                    next.remote_tip = next.local_tip.max(next.remote_tip) + 1;
                    next.local_tip = next.remote_tip;
                }
                P5Action::Push | P5Action::Pull => {}
                P5Action::DeleteWork if next.stream != 1 && !next.pending => {
                    next.streams_created = 0;
                    next.bound = false;
                }
                P5Action::DeleteWork => {}
            }
            next
        }

        fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
            let mut violations = Vec::new();
            if state.streams_created > 1 || state.stream > state.streams_created {
                violations.push(LawViolation {
                    law_id: LAW_SCHEMA.to_owned(),
                    detail: "invalid stream cardinality".to_owned(),
                    step_index,
                });
            }
            if state.pending && state.pending_bytes != Some(PENDING_BYTES) {
                violations.push(LawViolation {
                    law_id: LAW_PENDING.to_owned(),
                    detail: "pending work bytes were lost across switch".to_owned(),
                    step_index,
                });
            }
            violations
        }
    }

    #[test]
    fn p5_spec_bfs_and_calibration() {
        let laws = laws();
        assert!(laws.iter().all(|law| {
            !law.id.is_empty()
                && !law.statement.is_empty()
                && !law.authority.is_empty()
                && !law.limits.is_empty()
        }));
        assert_eq!(laws.len(), 4);

        let valid = P5Model { broken: false };
        let report = explore_bfs(&valid, 96, 8).expect("P5 BFS must find no violation");
        assert!(report.visited_states > 0);

        let broken = P5Model { broken: true };
        assert_calibration_fails("p5-broken-pending-calibration", LAW_PENDING, || {
            explore_bfs(&broken, 96, 8)
                .map(|_| ())
                .map_err(|error| error.violation)
        });
    }

    #[derive(Clone, Debug)]
    struct P5Observed {
        code: i32,
        stdout: String,
        stderr: String,
        action: P5Action,
        writes: Vec<WriteEvent>,
        remote_before: Oid,
        remote_after: Oid,
    }

    struct P5OracleDriver<'a> {
        fixture: &'a OracleFixture,
        tracker: RefCell<ReachabilityTracker>,
    }

    fn advance_origin(origin: &Repository) -> TestResult {
        let parent = origin.find_commit(origin.refname_to_id(REMOTE_REF)?)?;
        let mut builder = origin.treebuilder(Some(&parent.tree()?))?;
        builder.insert("tracked.txt", origin.blob(INCOMING_BYTES)?, 0o100644)?;
        let tree = origin.find_tree(builder.write()?)?;
        let signature = parent.author();
        origin.commit(
            Some(REMOTE_REF),
            &signature,
            &signature,
            "P5 incoming change",
            &tree,
            &[&parent],
        )?;
        Ok(())
    }

    impl OracleDriver for P5OracleDriver<'_> {
        type ModelState = P5State;
        type Action = P5Action;
        type Observed = P5Observed;

        fn reset(&mut self) {
            *self.tracker.get_mut() = ReachabilityTracker::new();
        }

        fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action) {
            let model = P5Model { broken: false };
            *model_state = model.step(model_state, action);
        }

        fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
            let origin = Repository::open_bare(&self.fixture.origin).expect("P5 bare origin");
            if *action == P5Action::Pull {
                advance_origin(&origin).expect("seed an incoming commit before measuring pull");
            }
            let before = snapshot_tree_digests(&self.fixture.root).expect("P5 pre-action snapshot");
            let remote_before = origin
                .refname_to_id(REMOTE_REF)
                .expect("P5 pre-action remote tip");
            let (code, stdout, stderr) = match action {
                P5Action::Create => self.fixture.raw(&["stream", "create", "p5-work"]),
                P5Action::List => self.fixture.raw(&["stream"]),
                P5Action::SwitchDefault => self.fixture.raw(&["stream", "switch", "default"]),
                P5Action::SwitchWork => self.fixture.raw(&["stream", "switch", "p5-work"]),
                P5Action::SetPending => {
                    fs::write(self.fixture.root.join("tracked.txt"), PENDING_BYTES)
                        .expect("P5 pending edit");
                    let result = self.fixture.raw(&["change", "p5-pending"]);
                    if result.0 == 0 {
                        self.fixture
                            .raw(&["assign", "-c", "p5-pending", "tracked.txt"])
                    } else {
                        result
                    }
                }
                P5Action::Bind => self.fixture.raw(&["stream", "bind", "origin/main"]),
                P5Action::Unbind => self.fixture.raw(&["stream", "unbind"]),
                P5Action::Submit => {
                    self.fixture
                        .raw(&["submit", "-c", "p5-pending", "-d", "P5 pending commit"])
                }
                P5Action::Push => self.fixture.raw(&["push"]),
                P5Action::Pull => self.fixture.raw(&["pull"]),
                P5Action::DeleteWork => self.fixture.raw(&["stream", "delete", "p5-work"]),
            };
            let after = snapshot_tree_digests(&self.fixture.root).expect("P5 post-action snapshot");
            P5Observed {
                code,
                stdout,
                stderr,
                action: *action,
                writes: diff_tree_digests(&before, &after),
                remote_before,
                remote_after: origin
                    .refname_to_id(REMOTE_REF)
                    .expect("P5 post-action remote tip"),
            }
        }

        fn check_step(
            &self,
            model_state: &Self::ModelState,
            observed: &Self::Observed,
        ) -> Result<(), LawViolation> {
            use P5Action::*;
            use WriteEvent::{Created, Deleted, Modified};

            let law_id = match observed.action {
                Push | Pull => LAW_REMOTE,
                SetPending => LAW_PENDING,
                _ => LAW_SCHEMA,
            };
            require(
                law_id,
                observed.code == 0,
                format_args!(
                    "{:?} failed: {}\n{}",
                    observed.action, observed.stdout, observed.stderr
                ),
            )?;
            let writes = &observed.writes;
            let mut tracker = self.tracker.borrow_mut();
            let expected_write = |event| require_write(law_id, writes, event);
            match observed.action {
                Create => {
                    require(
                        law_id,
                        writes.iter().any(|event| {
                            matches!(event, Created(_) | Modified(_))
                                && write_path(event) == Path::new(STREAMS)
                        }),
                        format_args!("stream create did not write {STREAMS}: {writes:?}"),
                    )?;
                    expected_write(Created(WORK_REF_FILE.into()))?;
                    expected_write(Modified(".git/HEAD".into()))?;
                }
                List => {
                    require_clean_worktree(law_id, writes)?;
                    tracker.record_branch("P5-stream-list");
                }
                SwitchDefault | SwitchWork => {
                    expected_write(Modified(STREAMS.into()))?;
                    expected_write(Modified(".git/HEAD".into()))?;
                }
                Bind | Unbind | Push => expected_write(Modified(STREAMS.into()))?,
                SetPending => expected_write(Modified("tracked.txt".into()))?,
                Submit | Pull => expected_write(Modified(WORK_REF_FILE.into()))?,
                DeleteWork => {
                    expected_write(Modified(STREAMS.into()))?;
                    expected_write(Deleted(WORK_REF_FILE.into()))?;
                }
            }
            if model_state.pending {
                require(
                    LAW_PENDING,
                    fs::read(self.fixture.root.join("tracked.txt"))
                        .ok()
                        .as_deref()
                        == Some(PENDING_BYTES),
                    "pending work bytes were not preserved",
                )?;
                if matches!(observed.action, SwitchDefault | SwitchWork) {
                    tracker.record_law(LAW_PENDING);
                }
            }
            let bytes = fs::read(self.fixture.root.join(STREAMS))
                .map_err(|error| violation(LAW_SCHEMA, error))?;
            let state: Value =
                serde_json::from_slice(&bytes).map_err(|error| violation(LAW_SCHEMA, error))?;
            let streams = state["streams"]
                .as_object()
                .ok_or_else(|| violation(LAW_SCHEMA, "missing streams object"))?;
            let current = if model_state.stream == 1 {
                "p5-work"
            } else {
                "default"
            };
            require(
                LAW_SCHEMA,
                state["schemaVersion"] == 4
                    && streams.contains_key("default")
                    && streams.len() == 1 + usize::from(model_state.streams_created)
                    && streams.contains_key("p5-work") == (model_state.streams_created == 1)
                    && streams.values().all(|entry| {
                        entry["createdAt"]
                            .as_str()
                            .is_some_and(|time| !time.is_empty())
                    })
                    && state["current"].as_object().is_some_and(|entries| {
                        entries.len() == 1 && entries.values().all(|name| name == current)
                    }),
                format_args!("stream schema or state differs from the model: {state}"),
            )?;
            tracker.record_law(LAW_SCHEMA);
            if matches!(observed.action, Bind | Unbind | Push) {
                let entry = &state["streams"]["p5-work"];
                let binding = (entry["remote"].as_str(), entry["remoteBranch"].as_str());
                // WHY: `sd stream unbind` clears `remoteBranch` while keeping `remote` if previously set.
                let binding_ok = if model_state.bound {
                    binding == (Some("origin"), Some("main"))
                } else {
                    binding.1.is_none()
                };
                require(
                    LAW_REMOTE,
                    binding_ok,
                    format_args!("unexpected binding: {binding:?}"),
                )?;
            }
            if matches!(observed.action, Push | Pull) {
                let local_tip = Repository::open(&self.fixture.root)
                    .and_then(|repo| repo.refname_to_id(WORK_REF))
                    .map_err(|error| violation(LAW_REMOTE, error))?;
                require(
                    LAW_REMOTE,
                    local_tip == observed.remote_after,
                    "local and remote stream tips differ",
                )?;
                if observed.action == Push {
                    require(
                        LAW_REMOTE,
                        observed.remote_before != observed.remote_after,
                        "push did not advance the bare remote",
                    )?;
                    require_clean_worktree(LAW_REMOTE, writes)?;
                    tracker.record_law(LAW_REMOTE);
                } else {
                    expected_write(Modified("tracked.txt".into()))?;
                    require(
                        LAW_REMOTE,
                        observed.remote_before == observed.remote_after
                            && fs::read(self.fixture.root.join("tracked.txt"))
                                .ok()
                                .as_deref()
                                == Some(INCOMING_BYTES),
                        "pull did not check out the incoming bytes without modifying the remote",
                    )?;
                    tracker.record_branch("P5-pull");
                }
            }
            Ok(())
        }
    }

    #[test]
    fn p5_oracle_write_trace() -> TestResult {
        let fixture = OracleFixture::new("p5")?;
        let mut driver = P5OracleDriver {
            fixture: &fixture,
            tracker: RefCell::default(),
        };
        let actions = vec![
            P5Action::Create,
            P5Action::List,
            P5Action::SetPending,
            P5Action::SwitchDefault,
            P5Action::SwitchWork,
            P5Action::Bind,
            P5Action::Unbind,
            P5Action::Bind,
            P5Action::Submit,
            P5Action::Push,
            P5Action::Pull,
            P5Action::SwitchDefault,
            P5Action::DeleteWork,
        ];
        run_history(&mut driver, P5State::initial(), &actions)
            .map_err(|violation| format!("{violation:?}"))?;
        driver.tracker.borrow().assert_all_reached(&[
            LAW_SCHEMA,
            LAW_PENDING,
            LAW_REMOTE,
            "P5-stream-list",
            "P5-pull",
        ])?;
        assert_eq!(fs::read(fixture.root.join("tracked.txt"))?, b"base\n");
        let (rewind_code, rewind_out, rewind_err) = fixture.raw(&["rewind", "-n", "./*@HEAD"]);
        assert_eq!(rewind_code, 0, "sd rewind -n ./*@HEAD failed: {rewind_err}");
        let rewind_json: Value = serde_json::from_str(&rewind_out)?;
        assert_eq!(rewind_json["ok"], true);
        let (rewind_apply_code, rewind_apply_out, rewind_apply_err) =
            fixture.raw(&["rewind", "-f", "./...@HEAD"]);
        assert_eq!(
            rewind_apply_code, 0,
            "sd rewind -f ./... failed: {rewind_apply_err}"
        );
        let rewind_apply_json: Value = serde_json::from_str(&rewind_apply_out)?;
        assert_eq!(rewind_apply_json["ok"], true);
        Ok(())
    }

    /// A rewind changes only the worktree and the pending list, so `revert` can always go back.
    /// Adds one commit with one new file to `main` in the remote repository.
    fn publish_remote_file(fixture: &OracleFixture, path: &str) -> TestResult {
        publish_remote_text(fixture, path, "incoming\n")
    }

    fn publish_remote_text(fixture: &OracleFixture, path: &str, text: &str) -> TestResult {
        let remote = Repository::open(&fixture.origin)?;
        let parent = remote.find_reference("refs/heads/main")?.peel_to_commit()?;
        let mut update = git2::build::TreeUpdateBuilder::new();
        update.upsert(path, remote.blob(text.as_bytes())?, git2::FileMode::Blob);
        let tree = remote.find_tree(update.create_updated(&remote, &parent.tree()?)?)?;
        let author = parent.author();
        remote.commit(
            Some("refs/heads/main"),
            &author,
            &author,
            path,
            &tree,
            &[&parent],
        )?;
        Ok(())
    }

    fn run_ok(fixture: &OracleFixture, args: &[&str]) -> TestResult<Value> {
        let (code, stdout, stderr) = fixture.raw(args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        Ok(serde_json::from_str(&stdout)?)
    }

    fn run_refused(fixture: &OracleFixture, args: &[&str], reason: &str) {
        let (code, stdout, _) = fixture.raw(args);
        assert_ne!(code, 0, "{args:?}: {stdout}");
        assert!(stdout.contains(reason), "{args:?}: {stdout}");
        assert!(!stdout.contains("guarded operation"), "{args:?}: {stdout}");
    }

    fn submit_file(fixture: &OracleFixture, path: &str, text: &str) -> TestResult {
        let full = fixture.root.join(path);
        fs::create_dir_all(full.parent().ok_or("fixture file has no parent")?)?;
        fs::write(full, text)?;
        run_ok(fixture, &["submit", "-d", path])?;
        Ok(())
    }

    fn write_nested_repository(root: &Path) -> TestResult {
        Repository::init(root.join("nested"))?;
        fs::write(root.join("nested/own.txt"), "own\n")?;
        Ok(())
    }

    fn require_nested_repository(root: &Path, label: &str) -> TestResult {
        let own = fs::read_to_string(root.join("nested/own.txt"))?;
        assert_eq!(own, "own\n", "{label}");
        Repository::open(root.join("nested"))?;
        Ok(())
    }

    /// Pull refuses open work, and a move made outside Soda must stay one move.
    #[test]
    fn p5_refused_pull_keeps_a_move_made_outside_soda() -> TestResult {
        let fixture = OracleFixture::new("p5-pull-move")?;
        run_ok(&fixture, &["pull"])?;
        fs::create_dir(fixture.root.join("moved"))?;
        fs::rename(
            fixture.root.join("tracked.txt"),
            fixture.root.join("moved/tracked.txt"),
        )?;
        let require_move = || -> TestResult {
            let status = run_ok(&fixture, &["status"])?;
            let files = status["data"]["files"].as_array().ok_or("status files")?;
            assert_eq!(files.len(), 1, "{status}");
            assert_eq!(files[0]["action"], "move", "{status}");
            assert_eq!(files[0]["path"], "moved/tracked.txt", "{status}");
            assert_eq!(files[0]["oldPath"], "tracked.txt", "{status}");
            Ok(())
        };
        require_move()?;
        publish_remote_file(&fixture, "incoming.txt")?;
        run_refused(&fixture, &["pull"], "moved/tracked.txt");
        assert!(!fixture.root.join("incoming.txt").exists());
        require_move()
    }

    /// An untracked nested repository must stop an update only when the update would write to it.
    #[test]
    fn p5_pull_keeps_an_untracked_nested_repository() -> TestResult {
        for stream in [None, Some("topic")] {
            for (incoming, allowed) in [
                ("incoming.txt", true),
                ("nested/own.txt", false),
                ("NESTED/other.txt", false),
                ("nested", false),
            ] {
                for diverged in [false, true] {
                    let label = format!("{stream:?} {incoming} diverged={diverged}");
                    let fixture = OracleFixture::new("p5-pull-nested")?;
                    run_ok(&fixture, &["pull"])?;
                    if let Some(stream) = stream {
                        run_ok(&fixture, &["stream", "create", stream])?;
                    }
                    if diverged {
                        submit_file(&fixture, "local.txt", "local\n")?;
                    }
                    publish_remote_file(&fixture, incoming)?;
                    write_nested_repository(&fixture.root)?;
                    if allowed {
                        run_ok(&fixture, &["pull"])?;
                        assert!(fixture.root.join(incoming).is_file(), "{label}");
                    } else {
                        run_refused(&fixture, &["pull"], "nested/");
                    }
                    require_nested_repository(&fixture.root, &label)?;
                }
            }
        }
        Ok(())
    }

    /// The commits that `main` has and the remote does not have, oldest first.
    fn outgoing(fixture: &OracleFixture) -> TestResult<Vec<Oid>> {
        let repository = Repository::open(&fixture.root)?;
        let mut walk = repository.revwalk()?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)?;
        walk.push_ref("refs/heads/main")?;
        walk.hide(remote_main(fixture)?)?;
        Ok(walk.collect::<Result<_, _>>()?)
    }

    fn remote_main(fixture: &OracleFixture) -> TestResult<Oid> {
        Ok(Repository::open(&fixture.origin)?.refname_to_id("refs/heads/main")?)
    }

    /// Everything that a refused pull must leave alone.
    fn local_state(fixture: &OracleFixture) -> TestResult<(Oid, Vec<u8>, Oid, Value)> {
        let repository = Repository::open(&fixture.root)?;
        assert!(!repository.head_detached()?);
        let head = repository.head()?.target().ok_or("HEAD target")?;
        let index = fs::read(repository.path().join("index"))?;
        let status = run_ok(fixture, &["status"])?;
        Ok((
            head,
            index,
            remote_main(fixture)?,
            status["data"]["files"].clone(),
        ))
    }

    /// Requires that a preview explains the refusal, and that the pull changes nothing.
    fn require_rebase_refusal(fixture: &OracleFixture, code: &str) -> TestResult<Value> {
        let before = local_state(fixture)?;
        let preview = run_ok(fixture, &["pull", "-n"])?;
        assert_eq!(preview["data"][0]["blocked"]["code"], code, "{preview}");
        let (exit, stdout, _) = fixture.raw(&["pull"]);
        assert_eq!(exit, 1, "{stdout}");
        let refusal: Value = serde_json::from_str(&stdout)?;
        assert_eq!(refusal["detail"]["code"], code, "{refusal}");
        // The hint may name the merge only if the merge can succeed.
        let merge_helps = !["unrelated-histories", "ignored-files"].contains(&code);
        let hint = refusal["hint"].as_str().ok_or("refusal hint")?;
        assert_eq!(hint.contains("sd pull -M merge"), merge_helps, "{refusal}");
        assert_eq!(local_state(fixture)?, before, "{code}");
        Ok(refusal)
    }

    /// Two local commits stay two outgoing commits, however often the remote changes.
    #[test]
    fn p5_linear_pull_repeated_updates() -> TestResult {
        let fixture = OracleFixture::new("p5-linear-pull")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "one.txt", "one\n")?;
        submit_file(&fixture, "two.txt", "two\n")?;
        let repository = Repository::open(&fixture.root)?;
        let original = outgoing(&fixture)?;
        assert_eq!(original.len(), 2);
        for update in ["r1.txt", "r2.txt", "r3.txt"] {
            publish_remote_file(&fixture, update)?;
            let previous = outgoing_from_head(&repository)?;
            let remote = remote_main(&fixture)?;
            let before = local_state(&fixture)?;
            let preview = run_ok(&fixture, &["pull", "-n"])?["data"][0].clone();
            assert_eq!(preview["mode"], "rebase", "{preview}");
            assert_eq!(preview["rewritesHistory"], true, "{preview}");
            assert_eq!(preview["replay"][0]["subject"], "one.txt", "{preview}");
            assert_eq!(preview["replay"][1]["subject"], "two.txt", "{preview}");
            assert!(preview["blocked"].is_null(), "{preview}");
            assert_eq!(local_state(&fixture)?, before);

            let pulled = run_ok(&fixture, &["pull"])?["data"][0].clone();
            assert_eq!(pulled["status"], "rebased", "{pulled}");
            assert_eq!(pulled["pulled"], 1, "{pulled}");
            assert_eq!(pulled["replayed"], 2, "{pulled}");
            assert_eq!(pulled["previousTip"], previous.to_string(), "{pulled}");
            let now = outgoing(&fixture)?;
            assert_eq!(now.len(), 2, "{pulled}");
            assert_eq!(repository.find_commit(now[0])?.parent_id(0)?, remote);
            assert_eq!(repository.find_commit(now[1])?.parent_id(0)?, now[0]);
            for (index, (old, new)) in original.iter().zip(&now).enumerate() {
                let (old, new) = (repository.find_commit(*old)?, repository.find_commit(*new)?);
                assert_eq!(new.parent_count(), 1);
                assert_eq!(new.message_bytes(), old.message_bytes());
                assert_eq!(new.author().email_bytes(), old.author().email_bytes());
                assert_eq!(new.author().when(), old.author().when());
                let mapping = &pulled["rewrittenCommits"][index];
                assert_eq!(mapping["new"], new.id().to_string(), "{pulled}");
            }
            let saved = pulled["recoveryRef"].as_str().ok_or("recovery reference")?;
            assert_eq!(repository.refname_to_id(saved)?, previous);
            assert_eq!(remote_main(&fixture)?, remote);
            assert_eq!(
                run_ok(&fixture, &["status"])?["data"]["summary"]["clean"],
                true
            );
        }
        for path in ["one.txt", "two.txt", "r1.txt", "r2.txt", "r3.txt"] {
            assert!(fixture.root.join(path).is_file(), "{path}");
        }
        let head = outgoing_from_head(&repository)?;
        assert_eq!(run_ok(&fixture, &["pull"])?["data"][0]["status"], "ahead");
        assert_eq!(outgoing_from_head(&repository)?, head);
        Ok(())
    }

    fn outgoing_from_head(repository: &Repository) -> TestResult<Oid> {
        Ok(repository.head()?.target().ok_or("HEAD target")?)
    }

    /// `sd undo` does not cover a pull, so the old commits must stay readable.
    #[test]
    fn p5_linear_pull_keeps_the_old_tip_readable() -> TestResult {
        let fixture = OracleFixture::new("p5-linear-recovery")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "one.txt", "one\n")?;
        let before = outgoing(&fixture)?[0].to_string();
        publish_remote_file(&fixture, "incoming.txt")?;
        let pulled = run_ok(&fixture, &["pull"])?;
        let saved = pulled["data"][0]["recoveryRef"]
            .as_str()
            .ok_or("recovery reference")?;
        let described = run_ok(&fixture, &["describe", saved])?;
        assert!(described.to_string().contains(&before), "{described}");
        Ok(())
    }

    /// The bound branch does not have the commit, but another remote branch does.
    #[test]
    fn p5_linear_pull_refuses_published_history() -> TestResult {
        let fixture = OracleFixture::new("p5-linear-published")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "one.txt", "one\n")?;
        let shared = outgoing(&fixture)?[0];
        submit_file(&fixture, "two.txt", "two\n")?;
        let repository = Repository::open(&fixture.root)?;
        repository.reference("refs/remotes/origin/review", shared, false, "test")?;
        publish_remote_file(&fixture, "incoming.txt")?;
        let refusal = require_rebase_refusal(&fixture, "published-commit")?;
        assert_eq!(refusal["detail"]["commit"], shared.to_string(), "{refusal}");

        // A recorded push is evidence too, after the remote branch is gone.
        repository
            .find_reference("refs/remotes/origin/review")?
            .delete()?;
        let path = fixture.root.join(STREAMS);
        let mut state: Value = serde_json::from_slice(&fs::read(&path)?)?;
        state["streams"]["default"]["lastPushedTip"] = json!(shared.to_string());
        fs::write(&path, serde_json::to_vec(&state)?)?;
        require_rebase_refusal(&fixture, "published-commit")?;
        Ok(())
    }

    /// A merge can hold content that neither parent has.
    #[test]
    fn p5_linear_pull_preserves_resolution() -> TestResult {
        let fixture = OracleFixture::new("p5-linear-resolution")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "shared.txt", "local\n")?;
        publish_remote_file(&fixture, "shared.txt")?;
        let conflicted = run_ok(&fixture, &["pull", "-M", "merge"])?;
        assert_eq!(
            conflicted["data"][0]["status"], "conflicted",
            "{conflicted}"
        );
        fs::write(fixture.root.join("shared.txt"), "resolved by hand\n")?;
        run_ok(&fixture, &["resolve", "shared.txt"])?;
        run_ok(&fixture, &["continue"])?;
        let repository = Repository::open(&fixture.root)?;
        let merge = repository.head()?.peel_to_commit()?;
        assert_eq!(merge.parent_count(), 2);

        publish_remote_file(&fixture, "incoming.txt")?;
        let refusal = require_rebase_refusal(&fixture, "merge-commit")?;
        let commit = merge.id().to_string();
        assert_eq!(refusal["detail"]["commit"], commit, "{refusal}");
        let text = fs::read_to_string(fixture.root.join("shared.txt"))?;
        assert_eq!(text, "resolved by hand\n");
        // The named alternative must work.
        let merged = run_ok(&fixture, &["pull", "-M", "merge"])?;
        assert_eq!(merged["data"][0]["status"], "merged", "{merged}");
        Ok(())
    }

    /// The first commit replays and the second does not, so nothing may be installed.
    #[test]
    fn p5_linear_pull_conflict_preserves_original() -> TestResult {
        let fixture = OracleFixture::new("p5-linear-conflict")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "one.txt", "one\n")?;
        submit_file(&fixture, "two.txt", "two\n")?;
        let second = outgoing(&fixture)?[1].to_string();
        publish_remote_file(&fixture, "two.txt")?;
        let refusal = require_rebase_refusal(&fixture, "conflict")?;
        assert_eq!(refusal["detail"]["commit"], second, "{refusal}");
        assert_eq!(refusal["detail"]["step"], 2, "{refusal}");
        assert_eq!(refusal["detail"]["paths"], json!(["two.txt"]), "{refusal}");
        Ok(())
    }

    /// Every other state that a replay cannot keep must stop the pull first.
    #[test]
    fn p5_linear_pull_refuses_states_that_it_cannot_keep() -> TestResult {
        let diverge = |label: &str, local: &str, text: &str| -> TestResult<OracleFixture> {
            let fixture = OracleFixture::new(label)?;
            fs::write(fixture.root.join(".git/info/exclude"), "*.ignored\n")?;
            run_ok(&fixture, &["pull"])?;
            submit_file(&fixture, local, text)?;
            Ok(fixture)
        };

        // The remote already has the same change.
        let fixture = diverge("p5-linear-applied", "same.txt", "incoming\n")?;
        publish_remote_file(&fixture, "same.txt")?;
        require_rebase_refusal(&fixture, "already-applied")?;

        // The pull would replace a file that the user can never see in the status.
        let fixture = diverge("p5-linear-ignored", "one.txt", "one\n")?;
        publish_remote_file(&fixture, "cache.ignored")?;
        fs::write(fixture.root.join("cache.ignored"), "mine\n")?;
        require_rebase_refusal(&fixture, "ignored-files")?;
        let text = fs::read_to_string(fixture.root.join("cache.ignored"))?;
        assert_eq!(text, "mine\n");

        // Another Git operation is not finished.
        let fixture = diverge("p5-linear-operation", "one.txt", "one\n")?;
        publish_remote_file(&fixture, "incoming.txt")?;
        let head = local_state(&fixture)?.0;
        fs::write(fixture.root.join(".git/MERGE_HEAD"), format!("{head}\n"))?;
        let preview = run_ok(&fixture, &["pull", "-n"])?;
        let code = &preview["data"][0]["blocked"]["code"];
        assert_eq!(code, "operation-in-progress", "{preview}");
        assert_ne!(fixture.raw(&["pull"]).0, 0);
        assert_eq!(outgoing(&fixture)?, [head]);

        // Open work and staged work.
        let fixture = diverge("p5-linear-dirty", "one.txt", "one\n")?;
        publish_remote_file(&fixture, "incoming.txt")?;
        fs::write(fixture.root.join("tracked.txt"), "mine\n")?;
        let before = local_state(&fixture)?;
        let preview = run_ok(&fixture, &["pull", "-n"])?;
        let blocked = &preview["data"][0]["blocked"];
        assert_eq!(blocked["code"], "open-files", "{preview}");
        assert_eq!(blocked["paths"], json!(["tracked.txt"]), "{preview}");
        run_refused(&fixture, &["pull"], "tracked.txt");
        assert_eq!(local_state(&fixture)?, before);

        // The histories have no common commit.
        let fixture = diverge("p5-linear-unrelated", "one.txt", "one\n")?;
        let remote = Repository::open(&fixture.origin)?;
        let main = remote.find_reference("refs/heads/main")?.peel_to_commit()?;
        let author = main.author();
        let root = remote.commit(None, &author, &author, "root", &main.tree()?, &[])?;
        remote.reference("refs/heads/main", root, true, "test")?;
        require_rebase_refusal(&fixture, "unrelated-histories")?;
        Ok(())
    }

    /// A sidequest records its start commit, so the pull must not rewrite that commit.
    #[test]
    fn p5_linear_pull_keeps_the_base_of_a_sidequest() -> TestResult {
        let fixture = OracleFixture::new("p5-linear-sidequest")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "one.txt", "one\n")?;
        let started = run_ok(&fixture, &["sidequest", "start", "child", "-s", "off"])?;
        let side = started["data"][0]["path"].as_str().ok_or("child path")?;
        fs::write(Path::new(side).join("child.txt"), "child\n")?;
        let (code, out, err) =
            run_in_process_cli(Path::new(side), &fixture.home, ["submit", "-d", "child"]);
        assert_eq!(code, 0, "{out}{err}");
        publish_remote_file(&fixture, "incoming.txt")?;
        let refusal = require_rebase_refusal(&fixture, "dependent-stream")?;
        let error = refusal["error"].as_str().unwrap_or_default();
        assert!(error.contains("stream child"), "{refusal}");

        // After the sidequest lands, its commits are local commits like all others.
        run_ok(&fixture, &["sidequest", "finish", "child"])?;
        let pulled = run_ok(&fixture, &["pull"])?;
        assert_eq!(pulled["data"][0]["status"], "rebased", "{pulled}");
        assert_eq!(outgoing(&fixture)?.len(), 2);
        assert!(fixture.root.join("child.txt").is_file());
        Ok(())
    }

    /// `-M` wins over the setting, and the setting wins over the built-in rebase.
    #[test]
    fn p5_pull_mode_comes_from_the_switch_then_the_setting() -> TestResult {
        let cases: [(&[&str], &[&str], &str); 5] = [
            (&[], &[], "rebased"),
            (&[], &["-M", "merge"], "merged"),
            (&["merge"], &[], "merged"),
            (&["merge"], &["-M", "rebase"], "rebased"),
            (&["rebase"], &[], "rebased"),
        ];
        for (setting, switch, expected) in cases {
            let fixture = OracleFixture::new("p5-pull-mode")?;
            run_ok(&fixture, &["pull"])?;
            for mode in setting {
                run_ok(&fixture, &["config", "set", "pull.integrationMode", mode])?;
            }
            submit_file(&fixture, "one.txt", "one\n")?;
            publish_remote_file(&fixture, "incoming.txt")?;
            let args = [&["pull"], switch].concat();
            let pulled = run_ok(&fixture, &args)?;
            assert_eq!(
                pulled["data"][0]["status"], expected,
                "{setting:?} {switch:?}"
            );
            let parents = Repository::open(&fixture.root)?
                .head()?
                .peel_to_commit()?
                .parent_count();
            assert_eq!(parents, if expected == "merged" { 2 } else { 1 });
        }

        let fixture = OracleFixture::new("p5-pull-mode-refusal")?;
        run_refused(&fixture, &["pull", "-M"], "-M");
        run_refused(
            &fixture,
            &["pull", "-M", "squash"],
            "must be rebase or merge",
        );
        run_refused(&fixture, &["pull", "-M", "merge", "-f"], "-f or -e");
        run_refused(&fixture, &["pull", "-M", "rebase", "-e"], "-f or -e");
        run_refused(
            &fixture,
            &["config", "set", "pull.integrationMode", "squash"],
            "must be rebase or merge",
        );
        run_ok(&fixture, &["stream", "create", "topic"])?;
        run_refused(&fixture, &["pull", "-M", "merge"], "always rebases");
        run_ok(&fixture, &["stream", "bind", "origin/main"])?;
        run_refused(&fixture, &["pull", "-M", "rebase"], "default stream");
        Ok(())
    }

    /// Sync takes the same mode as pull, and publishes the result.
    #[test]
    fn p5_sync_mode_comes_from_the_switch_then_the_setting() -> TestResult {
        let cases: [(&[&str], &[&str], &str); 5] = [
            (&[], &[], "rebased"),
            (&[], &["-M", "merge"], "merged"),
            (&["merge"], &[], "merged"),
            (&["merge"], &["-M", "rebase"], "rebased"),
            (&[], &["-f"], "rebased"),
        ];
        for (setting, switch, expected) in cases {
            let label = format!("{setting:?} {switch:?}");
            let fixture = OracleFixture::new("p5-sync-mode")?;
            run_ok(&fixture, &["pull"])?;
            for mode in setting {
                run_ok(&fixture, &["config", "set", "pull.integrationMode", mode])?;
            }
            submit_file(&fixture, "one.txt", "one\n")?;
            publish_remote_file(&fixture, "incoming.txt")?;
            let incoming = remote_main(&fixture)?;
            let before = local_state(&fixture)?;
            let preview = run_ok(&fixture, &[&["sync", "-n"], switch].concat())?;
            let rebase = expected == "rebased";
            let mode = if rebase { "rebase" } else { "merge" };
            assert_eq!(preview["data"][0]["mode"], mode, "{label}: {preview}");
            assert_eq!(local_state(&fixture)?, before, "{label}");

            let synced = run_ok(&fixture, &[&["sync"], switch].concat())?;
            let result = &synced["data"][0];
            assert_eq!(result["pullStatus"], expected, "{label}: {synced}");
            assert_eq!(result["pushStatus"], "published", "{label}: {synced}");
            assert_eq!(result["published"] == true, rebase, "{label}: {synced}");
            let repository = Repository::open(&fixture.root)?;
            let head = repository.head()?.peel_to_commit()?;
            assert_eq!(head.parent_count(), if rebase { 1 } else { 2 }, "{label}");
            assert_eq!(remote_main(&fixture)?, head.id(), "{label}");
            assert!(
                head.parent_ids().any(|parent| parent == incoming),
                "{label}"
            );
        }
        Ok(())
    }

    /// A refused sync must not push, and its hint must name sync.
    #[test]
    fn p5_refused_sync_changes_and_publishes_nothing() -> TestResult {
        let fixture = OracleFixture::new("p5-sync-refused")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "shared.txt", "local\n")?;
        publish_remote_file(&fixture, "shared.txt")?;
        let before = local_state(&fixture)?;
        let preview = run_ok(&fixture, &["sync", "-n"])?;
        let blocked = &preview["data"][0]["blocked"];
        assert_eq!(blocked["code"], "conflict", "{preview}");
        let (code, out, _) = fixture.raw(&["sync"]);
        assert_eq!(code, 1, "{out}");
        let refusal: Value = serde_json::from_str(&out)?;
        assert_eq!(refusal["detail"]["code"], "conflict", "{refusal}");
        assert_eq!(refusal["detail"]["paths"], json!(["shared.txt"]));
        let hint = refusal["hint"].as_str().ok_or("refusal hint")?;
        assert!(hint.contains("sd sync -M merge"), "{refusal}");
        assert_eq!(local_state(&fixture)?, before);
        Ok(())
    }

    /// Publication law: only a command that asks for a push publishes. The command that started the
    /// merge does not matter, and a finished sync says that its result is still local.
    #[test]
    fn p5_only_a_command_that_asks_for_a_push_publishes_a_finished_merge() -> TestResult {
        for started in ["sync", "pull"] {
            for (finish, publishes) in [
                (&["continue"][..], false),
                (&["merge", "continue"][..], false),
                (&["submit", "-d", "done"][..], false),
                (&["submit", "-p", "-d", "done"][..], true),
            ] {
                let label = format!("{started}, then {finish:?}");
                let fixture = OracleFixture::new("p5-publication")?;
                run_ok(&fixture, &["pull"])?;
                submit_file(&fixture, "shared.txt", "local\n")?;
                publish_remote_file(&fixture, "shared.txt")?;
                let incoming = remote_main(&fixture)?;
                let stopped = run_ok(&fixture, &[started, "-M", "merge"])?;
                assert_eq!(stopped["data"][0]["status"], "conflicted", "{stopped}");
                assert_eq!(remote_main(&fixture)?, incoming, "{label}");
                fs::write(fixture.root.join("shared.txt"), "both\n")?;
                run_ok(&fixture, &["resolve", "shared.txt"])?;

                let done = run_ok(&fixture, finish)?;
                let repository = Repository::open(&fixture.root)?;
                let head = repository.head()?.peel_to_commit()?;
                assert_eq!(head.parent_count(), 2, "{label}: {done}");
                let result = &done["data"][0];
                assert!(result["publishRemote"].is_null(), "{label}: {done}");
                if publishes {
                    assert_eq!(remote_main(&fixture)?, head.id(), "{label}: {done}");
                    assert_eq!(result["push"]["commit"], head.id().to_string(), "{done}");
                    assert!(result["next"].is_null(), "{label}: {done}");
                    continue;
                }
                assert_eq!(remote_main(&fixture)?, incoming, "{label}: {done}");
                assert!(result["push"].is_null(), "{label}: {done}");
                if started == "sync" {
                    assert_eq!(result["published"], false, "{label}: {done}");
                    assert_eq!(result["next"], "sd push", "{label}: {done}");
                }
                run_ok(&fixture, &["push"])?;
                assert_eq!(remote_main(&fixture)?, head.id(), "{label}");
            }
        }
        Ok(())
    }

    /// A pull keeps pending edits on a local stream. `-u` keeps the pulled file and `-i` keeps the
    /// pending edit, as for a shelf restore.
    #[test]
    fn p5_carried_edits_on_a_local_stream_resolve_by_side() -> TestResult {
        for (args, expected) in [
            (&["resolve", "shared.txt", "-r", "mine"][..], "pending\n"),
            (&["resolve", "shared.txt", "-r", "other"][..], "incoming\n"),
            (&["resolve", "shared.txt", "-r", "base"][..], "first\n"),
        ] {
            let fixture = OracleFixture::new("p5-carry-sides")?;
            run_ok(&fixture, &["pull"])?;
            submit_file(&fixture, "shared.txt", "first\n")?;
            run_ok(&fixture, &["push"])?;
            run_ok(&fixture, &["stream", "create", "topic"])?;
            fs::write(fixture.root.join("shared.txt"), "pending\n")?;
            publish_remote_file(&fixture, "shared.txt")?;
            let pulled = run_ok(&fixture, &["pull"])?;
            let listed = run_ok(&fixture, &["conflicts", "-l"])?;
            let chunk = &listed["data"][0];
            assert_eq!(chunk["mine"], "cGVuZGluZwo=", "{pulled}\n{listed}");
            assert_eq!(chunk["other"], "aW5jb21pbmcK", "{listed}");
            assert!(chunk["mineRef"].is_string(), "{listed}");
            assert!(chunk["otherRef"].is_string(), "{listed}");
            let markers = fs::read_to_string(fixture.root.join("shared.txt"))?;
            assert!(
                markers.find("pending") < markers.find("incoming"),
                "{markers}"
            );

            run_ok(&fixture, args)?;
            assert_eq!(
                fs::read_to_string(fixture.root.join("shared.txt"))?,
                expected,
                "{args:?}"
            );
            let left = run_ok(&fixture, &["conflicts"])?;
            assert_eq!(left["data"], json!([]));
        }
        Ok(())
    }

    /// Side law: `mine` is your work and `other` is what it is combined with, in every operation.
    /// The direction in which Git combines them does not matter.
    #[test]
    fn p5_mine_is_always_your_work() -> TestResult {
        for case in [
            "pull",
            "stream merge",
            "sidequest merge",
            "sidequest rebase",
            "shelf",
            "pending",
        ] {
            let fixture = OracleFixture::new("p5-sides")?;
            run_ok(&fixture, &["pull"])?;
            submit_file(&fixture, "a.txt", "base\n")?;
            run_ok(&fixture, &["push"])?;
            let mut root = fixture.root.clone();
            let write = |root: &Path, text: &str| fs::write(root.join("a.txt"), text);
            match case {
                "pull" | "pending" => {
                    publish_remote_text(&fixture, "a.txt", "other\n")?;
                    if case == "pull" {
                        submit_file(&fixture, "a.txt", "mine\n")?;
                        run_ok(&fixture, &["pull", "-M", "merge"])?;
                    } else {
                        run_ok(&fixture, &["stream", "create", "topic"])?;
                        write(&root, "mine\n")?;
                        run_ok(&fixture, &["pull"])?;
                    }
                }
                "stream merge" => {
                    run_ok(&fixture, &["stream", "create", "feature"])?;
                    run_ok(&fixture, &["stream", "create", "topic"])?;
                    run_ok(&fixture, &["stream", "switch", "topic"])?;
                    submit_file(&fixture, "a.txt", "other\n")?;
                    run_ok(&fixture, &["stream", "switch", "feature"])?;
                    submit_file(&fixture, "a.txt", "mine\n")?;
                    run_ok(&fixture, &["merge", "topic"])?;
                }
                "shelf" => {
                    write(&root, "mine\n")?;
                    run_ok(&fixture, &["shelf", "save", "default"])?;
                    submit_file(&fixture, "a.txt", "other\n")?;
                    run_ok(&fixture, &["shelf", "restore"])?;
                }
                _ => {
                    let mode = case.trim_start_matches("sidequest ");
                    let start = ["sidequest", "start", "child", "-s", "off", "-M", mode];
                    let started = run_ok(&fixture, &start)?;
                    root = PathBuf::from(started["data"][0]["path"].as_str().ok_or("child path")?);
                    write(&root, "mine\n")?;
                    run_in(&fixture, &root, &["submit", "-d", "mine"])?;
                    submit_file(&fixture, "a.txt", "other\n")?;
                    run_ok(&fixture, &["sidequest", "refresh", "child"])?;
                }
            }

            let listed = run_in(&fixture, &root, &["conflicts", "-l"])?;
            let chunk = &listed["data"][0];
            assert_eq!(chunk["mine"], "bWluZQo=", "{case}: {listed}");
            assert_eq!(chunk["other"], "b3RoZXIK", "{case}: {listed}");
            assert_eq!(chunk["base"], "YmFzZQo=", "{case}: {listed}");
            assert!(chunk["mineRef"].is_string(), "{case}: {listed}");
            assert!(chunk["otherRef"].is_string(), "{case}: {listed}");
            let markers =
                fs::read_to_string(root.join("a.txt"))?.replace("||||||| base\nbase\n", "");
            assert_eq!(
                markers, "<<<<<<< mine\nmine\n=======\nother\n>>>>>>> other\n",
                "{case}"
            );

            let conflicted = FolderImage::save(&fixture.base);
            for (side, expected) in [("mine", "mine\n"), ("other", "other\n"), ("base", "base\n")] {
                conflicted.restore();
                run_in(&fixture, &root, &["resolve", "a.txt", "-r", side])?;
                let result = fs::read_to_string(root.join("a.txt"))?;
                assert_eq!(result, expected, "{case}, {side}");
            }
        }
        Ok(())
    }

    /// A sidequest replay writes only its conflicts to the worktree, and kept pending edits have no
    /// merge record. In both cases `abort` must not touch the user's other files.
    #[test]
    fn p5_abort_with_damaged_records_keeps_the_users_files() -> TestResult {
        for case in ["merge", "rebase", "pending"] {
            let fixture = OracleFixture::new("p5-damaged")?;
            run_ok(&fixture, &["pull"])?;
            submit_file(&fixture, "a.txt", "base\n")?;
            submit_file(&fixture, "own.txt", "base\n")?;
            run_ok(&fixture, &["push"])?;
            let mut root = fixture.root.clone();
            if case == "pending" {
                publish_remote_text(&fixture, "a.txt", "other\n")?;
                run_ok(&fixture, &["stream", "create", "topic"])?;
                fs::write(root.join("a.txt"), "mine\n")?;
                run_ok(&fixture, &["pull"])?;
            } else {
                let start = ["sidequest", "start", "child", "-s", "off", "-M", case];
                let started = run_ok(&fixture, &start)?;
                root = PathBuf::from(started["data"][0]["path"].as_str().ok_or("child path")?);
                fs::write(root.join("a.txt"), "mine\n")?;
                run_in(&fixture, &root, &["submit", "-d", "mine"])?;
                submit_file(&fixture, "a.txt", "other\n")?;
                run_ok(&fixture, &["sidequest", "refresh", "child"])?;
            }
            fs::write(root.join("own.txt"), "my edit\n")?;
            let before = fs::read_to_string(root.join("a.txt"))?;
            assert!(before.contains("<<<<<<< mine"), "{case}: {before}");

            let state = run_in(&fixture, &root, &["status"])?;
            let main = state["data"]["summary"]["repoRoot"]
                .as_str()
                .ok_or("root")?;
            assert!(!main.is_empty());
            let mut lists = Vec::new();
            for entry in fs::read_dir(fixture.root.join(".sd/worktrees"))? {
                let list = entry?.path().join("conflicts.json");
                if list.is_file() && fs::read_to_string(&list)?.contains("a.txt") {
                    lists.push(list);
                }
            }
            let [list] = lists.as_slice() else {
                return Err(format!("{case}: {lists:?}").into());
            };
            fs::write(list, "{")?;

            let aborted = run_in(&fixture, &root, &["abort"])?;
            let receipt = &aborted["data"][0];
            let own = fs::read_to_string(root.join("own.txt"))?;
            assert_eq!(own, "my edit\n", "{case}: {aborted}");
            let after = fs::read_to_string(root.join("a.txt"))?;
            if case == "pending" {
                assert_eq!(after, before, "{aborted}");
                assert_eq!(receipt["check"], json!(["a.txt", "own.txt"]), "{aborted}");
            } else {
                assert_eq!(after, "mine\n", "{case}: {aborted}");
                assert_eq!(receipt["restored"], json!(["a.txt"]), "{case}: {aborted}");
                fs::write(root.join("own.txt"), "base\n")?;
                run_ok(&fixture, &["sidequest", "refresh", "child"])?;
            }
            run_in(&fixture, &root, &["status"])?;
        }
        Ok(())
    }

    fn run_in(fixture: &OracleFixture, root: &Path, args: &[&str]) -> TestResult<Value> {
        let (code, stdout, stderr) = run_in_process_cli(root, &fixture.home, args.iter().copied());
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        Ok(serde_json::from_str(&stdout)?)
    }

    /// `continue` must move HEAD with the stream. Before, HEAD stayed on the old commit, the merged
    /// file looked like a new edit, and the stream could not publish.
    #[test]
    fn p5_continue_moves_a_named_stream_and_leaves_the_push_to_the_user() -> TestResult {
        for command in ["sync", "pull"] {
            let fixture = OracleFixture::new("p5-stream-continue")?;
            run_ok(&fixture, &["stream", "create", "review"])?;
            run_ok(&fixture, &["stream", "bind", "origin/main"])?;
            submit_file(&fixture, "shared.txt", "local\n")?;
            publish_remote_file(&fixture, "shared.txt")?;
            let stopped = run_ok(&fixture, &[command])?;
            assert_eq!(stopped["data"][0]["status"], "conflicted", "{stopped}");
            fs::write(fixture.root.join("shared.txt"), "both\n")?;
            run_ok(&fixture, &["resolve", "shared.txt"])?;
            let done = run_ok(&fixture, &["continue"])?;
            let repository = Repository::open(&fixture.root)?;
            let head = repository.head()?.target().ok_or("HEAD target")?;
            assert_eq!(done["data"][0]["commit"], head.to_string(), "{command}");
            assert_eq!(repository.refname_to_id("refs/sd/streams/review")?, head);
            let status = run_ok(&fixture, &["status"])?;
            assert_eq!(status["data"]["files"], json!([]), "{command}: {status}");
            assert_ne!(remote_main(&fixture)?, head);
            run_ok(&fixture, &["push"])?;
            assert_eq!(remote_main(&fixture)?, head, "{command}");
        }
        Ok(())
    }

    /// The merge is complete even if the push is refused, and the error must say so.
    #[test]
    fn p5_submit_reports_a_push_that_failed_after_the_merge() -> TestResult {
        let fixture = OracleFixture::new("p5-sync-continue-blocked")?;
        run_ok(&fixture, &["pull"])?;
        submit_file(&fixture, "shared.txt", "local\n")?;
        publish_remote_file(&fixture, "shared.txt")?;
        let incoming = remote_main(&fixture)?;
        run_ok(&fixture, &["sync", "-M", "merge"])?;
        run_ok(&fixture, &["resolve", "shared.txt", "-r", "other"])?;
        // The lock makes the remote readable but refuses the update, so only the push can fail.
        let lock = fixture.origin.join("refs").join("heads").join("main.lock");
        fs::write(&lock, "")?;
        let (code, out, _) = fixture.raw(&["submit", "-p", "-d", "done"]);
        assert_eq!(code, 1, "{out}");
        let refusal: Value = serde_json::from_str(&out)?;
        let repository = Repository::open(&fixture.root)?;
        let head = repository.head()?.peel_to_commit()?;
        assert_eq!(head.parent_count(), 2, "{refusal}");
        let commit = &refusal["detail"]["submit"]["commit"];
        assert_eq!(commit, &head.id().to_string(), "{refusal}");
        assert_eq!(remote_main(&fixture)?, incoming);
        fs::remove_file(&lock)?;
        run_ok(&fixture, &["push"])?;
        assert_eq!(remote_main(&fixture)?, head.id());
        Ok(())
    }

    /// Two pushes from the same base at the same time: one must be refused. Before the lease, both
    /// reported success and the remote lost the commit of one of them.
    #[test]
    fn p5_simultaneous_pushes_never_remove_a_published_commit() -> TestResult {
        let fixture = OracleFixture::new("p5-push-race")?;
        run_ok(&fixture, &["pull"])?;
        let peer = fixture.base.join("peer");
        let origin = fixture.origin.to_str().ok_or("origin path")?;
        let clone = Repository::clone(origin, &peer)?;
        clone.config()?.set_str("user.name", "Soda Oracle")?;
        clone
            .config()?
            .set_str("user.email", "oracle@example.invalid")?;
        let run = |root: &Path, args: &[&str]| run_in_process_cli(root, &fixture.home, args);
        assert_eq!(run(&peer, &["init"]).0, 0);
        let roots = [fixture.root.as_path(), peer.as_path()];
        for round in 0..4 {
            for (name, root) in ["a", "b"].iter().zip(roots) {
                fs::write(root.join(format!("{name}{round}.txt")), "new\n")?;
                let (code, out, _) = run(root, &["submit", "-d", name]);
                assert_eq!(code, 0, "{out}");
            }
            let start = std::sync::Barrier::new(2);
            let results = std::thread::scope(|scope| {
                roots
                    .map(|root| {
                        let start = &start;
                        let run = &run;
                        scope.spawn(move || {
                            start.wait();
                            run(root, &["push"])
                        })
                    })
                    .map(|thread| thread.join().unwrap_or((101, String::new(), String::new())))
            });
            let published = results.iter().filter(|result| result.0 == 0).count();
            assert_eq!(published, 1, "round {round}: {results:?}");
            for root in [roots[0], roots[1], roots[0]] {
                let (code, out, _) = run(root, &["sync"]);
                assert_eq!(code, 0, "round {round}: {out}");
            }
        }
        for round in 0..4 {
            for name in ["a", "b"] {
                assert!(fixture.root.join(format!("{name}{round}.txt")).is_file());
            }
        }
        Ok(())
    }

    /// A named stream is published for review, so its commits must keep their IDs.
    #[test]
    fn p5_bound_named_streams_still_merge() -> TestResult {
        let fixture = OracleFixture::new("p5-stream-merge")?;
        let created = fixture.raw(&["stream", "create", "review"]);
        assert_eq!(created.0, 0, "{created:?}");
        submit_file(&fixture, "one.txt", "one\n")?;
        run_ok(&fixture, &["stream", "bind", "origin/main"])?;
        for command in ["pull", "sync"] {
            run_refused(&fixture, &[command, "-M", "rebase"], "default stream");
        }
        publish_remote_file(&fixture, "incoming.txt")?;
        let pulled = run_ok(&fixture, &["pull"])?;
        assert_eq!(pulled["data"][0]["status"], "merged", "{pulled}");
        Ok(())
    }

    #[test]
    fn p5_stream_create_keeps_pending_work() -> TestResult {
        let fixture = OracleFixture::new("p5-create-pending")?;
        submit_file(&fixture, "edited.txt", "base\n")?;
        submit_file(&fixture, "deleted.txt", "base\n")?;
        fs::write(fixture.root.join("edited.txt"), "pending\n")?;
        fs::write(fixture.root.join("added.txt"), "pending\n")?;
        fs::remove_file(fixture.root.join("deleted.txt"))?;
        let before = run_ok(&fixture, &["status"])?["data"]["files"].clone();
        assert_eq!(before.as_array().map(Vec::len), Some(3), "{before}");

        run_ok(&fixture, &["stream", "create", "topic"])?;

        for path in ["edited.txt", "added.txt"] {
            assert_eq!(fs::read_to_string(fixture.root.join(path))?, "pending\n");
        }
        assert!(!fixture.root.join("deleted.txt").exists());
        let after = run_ok(&fixture, &["status"])?["data"]["files"].clone();
        assert_eq!(after, before);
        Ok(())
    }

    #[test]
    fn p5_a_subfolder_opens_the_same_repository_state() -> TestResult {
        let fixture = OracleFixture::new("p5-open-subfolder")?;
        submit_file(&fixture, "folder/file.txt", "base\n")?;
        let summary_in = |directory: &Path| -> TestResult<Value> {
            let (code, stdout, stderr) = run_in_process_cli(directory, &fixture.home, ["status"]);
            assert_eq!(code, 0, "{stdout}\n{stderr}");
            let summary = &serde_json::from_str::<Value>(&stdout)?["data"]["summary"];
            Ok(json!([
                summary["head"],
                summary["attachedRef"],
                summary["stream"],
                summary["repoRoot"]
            ]))
        };
        let folder = fixture.root.join("folder");
        let attached = summary_in(&fixture.root)?;
        assert_eq!(attached[1], "main");
        assert_eq!(summary_in(&folder)?, attached);

        run_ok(&fixture, &["stream", "create", "topic"])?;
        let detached = summary_in(&fixture.root)?;
        assert_eq!(detached[0], attached[0]);
        assert_ne!(detached[1], "main");
        assert_eq!(detached[2], "topic");
        assert_eq!(summary_in(&folder)?, detached);
        Ok(())
    }

    #[test]
    fn p5_stream_commands_work_beside_a_nested_repository() -> TestResult {
        for (path, allowed) in [("source.txt", true), ("nested/own.txt", false)] {
            let fixture = OracleFixture::new("p5-streams-nested")?;
            run_ok(&fixture, &["stream", "create", "source"])?;
            submit_file(&fixture, path, "source\n")?;
            run_ok(&fixture, &["stream", "switch", "default"])?;
            run_ok(&fixture, &["stream", "create", "topic"])?;
            submit_file(&fixture, "topic.txt", "topic\n")?;
            submit_file(&fixture, "last.txt", "last\n")?;
            let _ = fs::remove_dir(fixture.root.join("nested"));
            write_nested_repository(&fixture.root)?;

            let undone = run_ok(&fixture, &["unsubmit"])?;
            let changelist = undone["data"]["changelist"].as_str().ok_or("changelist")?;
            run_refused(&fixture, &["merge", "source"], "opened file(s)");
            run_ok(&fixture, &["submit", "-c", changelist, "-d", "last"])?;
            if allowed {
                run_ok(&fixture, &["stream", "switch", "source"])?;
                run_ok(&fixture, &["stream", "switch", "topic"])?;
                run_ok(&fixture, &["merge", "source"])?;
                run_ok(&fixture, &["continue"])?;
                assert!(fixture.root.join(path).is_file());
            } else {
                run_refused(&fixture, &["stream", "switch", "source"], "nested/");
                run_refused(&fixture, &["merge", "source"], "nested/");
            }
            require_nested_repository(&fixture.root, path)?;
        }
        Ok(())
    }

    #[test]
    fn p5_sidequest_finish_keeps_a_nested_repository_in_the_origin() -> TestResult {
        for (path, allowed) in [("side.txt", true), ("nested/own.txt", false)] {
            let fixture = OracleFixture::new("p5-finish-nested")?;
            let started = run_ok(
                &fixture,
                &[
                    "-g",
                    "sidequest.integrationMode=merge",
                    "sidequest",
                    "start",
                    "side",
                ],
            )?;
            let side = started["data"][0]["path"]
                .as_str()
                .ok_or_else(|| format!("sidequest path: {started}"))?;
            let side = Path::new(side);
            let file = side.join(path);
            fs::create_dir_all(file.parent().ok_or("sidequest file has no parent")?)?;
            fs::write(file, "side\n")?;
            let (code, stdout, stderr) =
                run_in_process_cli(side, &fixture.home, ["submit", "-d", "side"]);
            assert_eq!(code, 0, "{stdout}{stderr}");
            write_nested_repository(&fixture.root)?;
            let finish = ["sidequest", "finish", "side", "-d", "done"];
            if allowed {
                run_ok(&fixture, &finish)?;
                assert!(fixture.root.join(path).is_file());
            } else {
                run_refused(&fixture, &finish, "nested/");
            }
            require_nested_repository(&fixture.root, path)?;
        }
        Ok(())
    }

    #[test]
    fn p5_sidequest_oracle_local_finish_does_not_publish() -> TestResult {
        for preserve in [false, true] {
            let fixture = OracleFixture::new("p5-local-finish")?;
            let remote = Repository::open_bare(&fixture.origin)?;
            let before = remote.refname_to_id("refs/heads/main")?;
            let repo = Repository::open(&fixture.root)?;
            let base = repo.head()?.peel_to_commit()?.id();
            let started = run_ok(&fixture, &["sidequest", "start", "linear", "-s", "off"])?;
            let side = Path::new(
                started["data"][0]["path"]
                    .as_str()
                    .ok_or("sidequest path")?,
            );
            fs::write(side.join("local.txt"), "local\n")?;
            let (code, out, err) =
                run_in_process_cli(side, &fixture.home, ["submit", "-d", "local"]);
            assert_eq!(code, 0, "{out}{err}");
            let expected = Repository::open(side)?.head()?.peel_to_commit()?.id();
            assert_ne!(expected, before);
            let mut args = vec!["sidequest", "finish", "linear"];
            if preserve {
                args.extend(["-F", "preserve"]);
            }
            run_ok(&fixture, &args)?;
            let landed = repo.head()?.peel_to_commit()?;
            assert_eq!(landed.tree_id(), repo.find_commit(expected)?.tree_id());
            if preserve {
                assert_eq!(landed.id(), expected);
            } else {
                assert_eq!(landed.parent_count(), 1);
                assert_eq!(landed.parent_id(0)?, base);
                assert_ne!(landed.id(), expected);
            }
            assert_eq!(remote.refname_to_id("refs/heads/main")?, before);
        }
        Ok(())
    }

    #[test]
    fn p5_merge_accepts_the_default_stream() -> TestResult {
        let fixture = OracleFixture::new("p5-merge-default")?;
        run_ok(&fixture, &["stream", "create", "topic"])?;
        submit_file(&fixture, "topic.txt", "topic\n")?;
        run_ok(&fixture, &["stream", "switch", "default"])?;
        submit_file(&fixture, "main.txt", "main\n")?;
        run_ok(&fixture, &["stream", "switch", "topic"])?;
        run_ok(&fixture, &["merge", "default"])?;
        run_ok(&fixture, &["continue"])?;
        assert!(fixture.root.join("main.txt").is_file());
        let repository = Repository::open(&fixture.root)?;
        let head = repository.head()?.peel_to_commit()?;
        let main = repository.find_reference("refs/heads/main")?.target();
        assert_eq!(Some(head.parent_id(1)?), main);
        assert_eq!(
            run_ok(&fixture, &["merge", "default"])?["data"][0]["status"],
            "ahead"
        );
        Ok(())
    }

    fn stream_heads(fixture: &OracleFixture) -> TestResult<[String; 3]> {
        let repository = Repository::open(&fixture.root)?;
        assert!(repository.head_detached()?);
        let head = repository.head()?.target().ok_or("detached HEAD")?;
        let reference = repository.find_reference("refs/sd/streams/topic")?;
        let reference = reference.target().ok_or("stream reference")?;
        let state: Value = serde_json::from_str(&fs::read_to_string(fixture.root.join(STREAMS))?)?;
        let tip = state["streams"]["topic"]["tip"]
            .as_str()
            .unwrap_or_default();
        Ok([head.to_string(), reference.to_string(), tip.to_owned()])
    }

    #[test]
    fn p5_unsubmit_works_on_a_named_stream() -> TestResult {
        let fixture = OracleFixture::new("p5-unsubmit-named")?;
        run_ok(&fixture, &["stream", "create", "topic"])?;
        let base = stream_heads(&fixture)?;
        submit_file(&fixture, "one.txt", "one\n")?;
        let one = stream_heads(&fixture)?;
        submit_file(&fixture, "two.txt", "two\n")?;
        let result = run_ok(&fixture, &["unsubmit"])?;
        assert_eq!(stream_heads(&fixture)?, one);
        assert_eq!(result["data"]["reopened"]["total"], 1);
        let changelist = result["data"]["changelist"].as_str().ok_or("changelist")?;
        run_ok(&fixture, &["submit", "-c", changelist, "-d", "again"])?;
        let two = stream_heads(&fixture)?;
        assert_ne!(two, one);

        let preview = run_ok(&fixture, &["unsubmit", "-a", "-n"])?;
        assert_eq!(preview["data"]["removedCommits"], 2);
        run_ok(&fixture, &["unsubmit", "-a"])?;
        assert_eq!(stream_heads(&fixture)?, base);
        for path in ["one.txt", "two.txt"] {
            assert!(fixture.root.join(path).is_file(), "{path}");
        }
        let history: Value = serde_json::from_str(&fs::read_to_string(
            fixture.root.join(".sd/journal/undo/history.json"),
        )?)?;
        let last = history["undo"].as_array().and_then(|undo| undo.last());
        let event = last
            .and_then(|operation| operation["eventId"].as_str())
            .ok_or("unsubmit event")?;
        run_ok(&fixture, &["undo", event])?;
        assert_eq!(stream_heads(&fixture)?, two);
        run_ok(&fixture, &["redo", event])?;
        assert_eq!(stream_heads(&fixture)?, base);
        Ok(())
    }

    /// A stop between the reference, HEAD, and stream-tip writes must be recoverable.
    #[test]
    fn p5_unsubmit_resumes_on_a_named_stream_after_each_partial_write() -> TestResult {
        for moved in 0..=3 {
            let fixture = OracleFixture::new("p5-unsubmit-resume")?;
            run_ok(&fixture, &["stream", "create", "topic"])?;
            let parent = stream_heads(&fixture)?;
            submit_file(&fixture, "one.txt", "one\n")?;
            let old = stream_heads(&fixture)?;
            let repository = Repository::open(&fixture.root)?;
            let old_oid = git2::Oid::from_str(&old[0])?;
            let parent_oid = git2::Oid::from_str(&parent[0])?;
            let blob = repository
                .find_commit(old_oid)?
                .tree()?
                .get_name("one.txt")
                .ok_or("submitted file")?
                .id();
            let operation = Uuid::new_v4().to_string();
            let recovery = format!("refs/sd/recovery/unsubmit/{operation}");
            repository.reference(&recovery, old_oid, false, "test")?;
            let transaction = serde_json::json!({
                "version": 1, "operationId": operation,
                "targetRef": "refs/sd/streams/topic", "stream": "topic",
                "oldTip": old[0], "parent": parent[0],
                "expected": [{
                    "path": "one.txt", "action": "add", "oldBlob": blob.to_string(),
                    "parentBlob": null, "type": "text",
                }],
                "changelist": format!("unsubmit-{operation}"),
                "recoveryRef": recovery, "phase": "prepared",
                "createdAt": "1700000000", "updatedAt": "1700000000",
            });
            if moved > 0 {
                repository.reference("refs/sd/streams/topic", parent_oid, true, "test")?;
            }
            if moved > 1 {
                repository.set_head_detached(parent_oid)?;
            }
            if moved > 2 {
                let path = fixture.root.join(STREAMS);
                let mut state: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
                state["streams"]["topic"]["tip"] = serde_json::json!(parent[0]);
                fs::write(path, state.to_string())?;
            }
            let path = fixture
                .root
                .join(".sd/worktrees/main/unsubmit-transaction.json");
            fs::write(path, transaction.to_string())?;
            run_ok(&fixture, &["unsubmit"])?;
            assert_eq!(stream_heads(&fixture)?, parent, "moved={moved}");
            let opened = run_ok(&fixture, &["opened"])?;
            assert!(opened.to_string().contains("one.txt"), "{opened}");
        }
        Ok(())
    }

    #[test]
    fn p5_rewind_leaves_the_index_alone_and_revert_restores_head() -> TestResult {
        let fixture = OracleFixture::new("p5-rewind-revert")?;
        let read = || -> TestResult<String> {
            Ok(fs::read_to_string(fixture.root.join("tracked.txt"))?.replace("\r\n", "\n"))
        };
        let base = Repository::open(&fixture.root)?
            .head()?
            .target()
            .ok_or("base commit")?;
        fs::write(fixture.root.join("tracked.txt"), b"tip\n")?;
        let (code, stdout, stderr) = fixture.raw(&["submit", "-d", "tip"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let head_blob = Repository::open(&fixture.root)?
            .head()?
            .peel_to_tree()?
            .get_path(Path::new("tracked.txt"))?
            .id()
            .to_string();
        let git_dir = fixture.root.join(".git");
        let index = fs::read(git_dir.join("index"))?;

        let (code, stdout, stderr) = fixture.raw(&["rewind", &format!("tracked.txt@{base}")]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        assert_eq!(read()?, "base\n");
        assert_eq!(stderr, "", "a rewind must not report unstaged paths");
        assert_eq!(fs::read(git_dir.join("index"))?, index);
        let leftovers = fs::read_dir(&git_dir)?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("index."))
            .collect::<Vec<_>>();
        assert_eq!(leftovers, Vec::<String>::new());

        let pending_path = fixture.root.join(".sd/worktrees/main/pending.json");
        let mut pending: Value = serde_json::from_slice(&fs::read(&pending_path)?)?;
        let file = pending["changelists"]["default"]["files"][0].clone();
        assert_eq!(file["action"], "edit", "{pending}");
        assert_eq!(file["haveRev"], head_blob.as_str(), "{pending}");
        let (code, stdout, stderr) = fixture.raw(&["revert", "tracked.txt"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        assert_eq!(read()?, "tip\n");

        // Older versions and applied packs store a name instead of a blob ID.
        for symbolic in ["rewind", "head"] {
            fixture.raw(&["rewind", &format!("tracked.txt@{base}")]);
            pending = serde_json::from_slice(&fs::read(&pending_path)?)?;
            pending["changelists"]["default"]["files"][0]["haveRev"] = symbolic.into();
            fs::write(&pending_path, serde_json::to_vec_pretty(&pending)?)?;
            let (code, stdout, stderr) = fixture.raw(&["revert", "tracked.txt"]);
            assert_eq!(code, 0, "{symbolic}: {stdout}\n{stderr}");
            assert_eq!(read()?, "tip\n", "{symbolic}");
        }
        Ok(())
    }

    #[test]
    fn p5_empty_pushurl_checks_fallback_destinations() -> TestResult {
        let fixture = OracleFixture::new("p5-empty-pushurl")?;
        let mut config = Repository::open(&fixture.root)?.config()?;
        config.set_str("remote.origin.pushurl", "")?;
        config.set_multivar(
            "remote.origin.url",
            "^$",
            &fixture.root.to_string_lossy().replace('\\', "/"),
        )?;
        let (code, out, _) = fixture.raw(&["push", "-n"]);
        assert!(
            code == 1 && out.contains("exactly one effective push endpoint"),
            "{out}"
        );
        Ok(())
    }

    #[test]
    fn p5_split_publication_rejects_second_rewrite() -> TestResult {
        let fixture = OracleFixture::new("p5-second-rewrite")?;
        let local = Repository::open(&fixture.root)?;
        let destination = fixture.origin.with_file_name("publish.git");
        Repository::init_bare(&destination)?;
        let url = destination.to_str().ok_or("destination path")?;
        local.remote_set_pushurl("origin", Some(url))?;
        local
            .config()?
            .set_str("url.other.git.pushInsteadOf", url)?;
        for args in [&["push", "-n"][..], &["history", "-u", "-b", "origin/main"]] {
            let (code, out, _) = fixture.raw(args);
            assert!(code == 1 && out.contains("push endpoint changed"), "{out}");
        }
        Ok(())
    }

    #[test]
    fn p5_split_publication_pins_the_inspected_destination() -> TestResult {
        let fixture = OracleFixture::new("p5-push-destination")?;
        let local = Repository::open(&fixture.root)?;
        let source = local.refname_to_id("HEAD")?;
        let destination = fixture.origin.with_file_name("publish.git");
        let publish = Repository::init_bare(&destination)?;
        let url = destination.to_str().ok_or("destination path")?;
        local.remote_set_pushurl("origin", Some(url))?;
        let (code, out, err) = fixture.raw(&["push", "-n", "-e", "none"]);
        assert_eq!(code, 0, "{out} {err}");
        let preview: Value = serde_json::from_str(&out)?;
        assert_eq!(preview["data"][0]["pushEndpoint"], url);
        let id = preview["data"][0]["pushEndpointId"]
            .as_str()
            .ok_or("missing endpoint ID")?;
        assert!(preview["data"][0].get("remoteTip").is_none());
        assert_ne!(fixture.raw(&["history", "-u", "-l"]).0, 0);
        fs::write(fixture.root.join("tracked.txt"), PENDING_BYTES)?;
        let (code, out, err) = fixture.raw(&[
            "submit",
            "-d",
            "split",
            "-p",
            "-e",
            "none",
            "-E",
            id,
            "tracked.txt",
        ]);
        assert_eq!(code, 0, "{out} {err}");
        let receipt: Value = serde_json::from_str(&out)?;
        assert_eq!(receipt["data"][0]["push"]["pushEndpoint"], url);
        assert_eq!(receipt["data"][0]["push"]["pushEndpointId"], id);
        assert_eq!(
            publish.refname_to_id("refs/heads/main")?,
            local.refname_to_id("HEAD")?
        );
        assert_eq!(
            Repository::open(&fixture.origin)?.refname_to_id("refs/heads/main")?,
            source
        );
        Ok(())
    }

    #[test]
    fn p5_new_ref_history_excludes_live_sibling_ancestry() -> TestResult {
        let fixture = OracleFixture::new("p5-new-ref-history")?;
        let (code, out, err) = fixture.raw(&["stream", "bind", "origin/main"]);
        assert_eq!(code, 0, "{out} {err}");
        let local = Repository::open(&fixture.root)?;
        let publish_path = fixture.base.join("publish.git");
        let publish = git2::build::RepoBuilder::new()
            .bare(true)
            .clone(fixture.root.to_str().ok_or("fixture path")?, &publish_path)?;
        let parent = publish.find_commit(publish.refname_to_id("refs/heads/main")?)?;
        let signature = Signature::now("Soda Oracle", "oracle@example.invalid")?;
        let unrelated = publish.commit(
            Some("refs/heads/first"),
            &signature,
            &signature,
            "unrelated root",
            &parent.tree()?,
            &[],
        )?;
        let sibling = publish.commit(
            Some("refs/heads/sibling"),
            &signature,
            &signature,
            "remote-only sibling",
            &parent.tree()?,
            &[&parent],
        )?;
        publish.find_reference("refs/heads/main")?.delete()?;
        local.remote_set_pushurl("origin", Some(publish_path.to_str().ok_or("push path")?))?;
        fs::write(fixture.root.join("new.txt"), PENDING_BYTES)?;
        let (code, out, err) = fixture.raw(&["submit", "-d", "local only", "new.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let head = local.refname_to_id("HEAD")?;
        assert!(local.find_commit(sibling).is_err());
        let auto = ["history", "-u", "-t", "-b", "origin/main"];
        let (code, out, err) = fixture.raw(&auto);
        assert_eq!(code, 0, "{out} {err}");
        let absent: Value = serde_json::from_str(&out)?;
        let absent = &absent["data"];
        assert_eq!(absent["destinationExists"], false);
        assert_eq!(absent["head"], head.to_string());
        assert!(absent["pushEndpointId"].is_string());
        assert_eq!(absent.get("base"), Some(&Value::Null));
        assert!(local.find_reference("refs/remotes/origin/sibling").is_err());
        let (code, out, err) = fixture.raw(&["history", "-u", "-x"]);
        assert_eq!(code, 0, "{out} {err}");
        let result: Value = serde_json::from_str(&out)?;
        let data = &result["data"];
        assert_eq!(data["base"], Value::Null);
        assert_eq!(data["commits"].as_array().ok_or("commits")?.len(), 1);
        assert_eq!(data["commits"][0]["commit"], head.to_string());
        assert_eq!(absent["commits"], data["commits"]);
        assert_eq!(absent["pushEndpointId"], data["pushEndpointId"]);
        let (code, out, err) =
            fixture.raw(&["files", "-s", "-p", "-B", "-H", "tracked.txt", "new.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let shared: Value = serde_json::from_str(&out)?;
        assert_eq!(shared["data"]["commits"], absent["commits"]);
        assert_eq!(shared["data"]["pushEndpointId"], absent["pushEndpointId"]);
        assert_eq!(shared["data"]["destinationExists"], false);
        assert!(local.find_reference("refs/remotes/origin/sibling").is_err());
        for (args, count) in [
            (vec!["history", "-u", "-x", "tracked.txt"], 0),
            (vec!["history", "-u", "tracked.txt"], 1),
            (vec!["history", "-u", "-r", "none", "tracked.txt"], 1),
        ] {
            let (code, out, err) = fixture.raw(&args);
            assert_eq!(code, 0, "{out} {err}");
            let result: Value = serde_json::from_str(&out)?;
            assert_eq!(
                result["data"]["commits"].as_array().ok_or("commits")?.len(),
                count
            );
        }
        // A sibling contains the local parent, but the new destination does not.
        publish.reference("refs/heads/main", unrelated, false, "branch created")?;
        let (code, out, err) = fixture.raw(&auto);
        assert_eq!(code, 0, "{out} {err}");
        let present: Value = serde_json::from_str(&out)?;
        let present = &present["data"];
        assert_eq!(present["destinationExists"], true);
        assert_eq!(present["base"], unrelated.to_string());
        assert_eq!(present["head"], head.to_string());
        assert_eq!(present["pushEndpointId"], absent["pushEndpointId"]);
        let (code, out, err) = fixture.raw(&["history", "-u"]);
        assert_eq!(code, 0, "{out} {err}");
        let plain: Value = serde_json::from_str(&out)?;
        assert!(plain["data"].get("destinationExists").is_none());
        assert_eq!(present["commits"], plain["data"]["commits"]);
        assert!(present["commits"]
            .as_array()
            .ok_or("commits")?
            .iter()
            .any(|row| row["commit"] == parent.id().to_string()));
        let (code, out, err) = fixture.raw(&["history", "-u", "-x"]);
        assert_eq!(code, 1, "{out} {err}");
        assert!(out.contains("requires an absent remote branch"), "{out}");
        Ok(())
    }

    #[test]
    fn p5_files_push_endpoint_status_tracks_tip_and_ahead_behind() -> TestResult {
        let fixture = OracleFixture::new("p5-files-push-status")?;
        let local = Repository::open(&fixture.root)?;
        let publish_path = fixture.base.join("publish.git");
        let publish = git2::build::RepoBuilder::new().bare(true).clone(
            fixture.root.to_str().ok_or("fixture repository path")?,
            &publish_path,
        )?;
        let parent = publish.find_commit(publish.refname_to_id("refs/heads/main")?)?;
        let parent_tree = parent.tree()?;
        let mut builder = publish.treebuilder(Some(&parent_tree))?;
        builder.remove("tracked.txt")?;
        let tree = publish.find_tree(builder.write()?)?;
        let signature = Signature::new(
            "Soda Oracle",
            "oracle@example.invalid",
            &Time::new(1_700_000_001, 0),
        )?;
        let publish_tip = publish.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "delete tracked file on push endpoint",
            &tree,
            &[&parent],
        )?;
        let push_url = publish_path.to_str().ok_or("publish path")?;
        local.remote_set_pushurl("origin", Some(push_url))?;

        let (code, out, err) =
            fixture.raw(&["files", "-s", "-u", "-b", "origin/main", "tracked.txt"]);
        assert_eq!(code, 0, "fetch-oriented status failed: {out} {err}");
        let fetch_status: Value = serde_json::from_str(&out)?;
        assert_eq!(fetch_status["data"][0]["remoteExists"], true);

        let (code, out, err) = fixture.raw(&["push", "-n", "-b", "origin/main"]);
        assert_eq!(code, 0, "push preview failed: {out} {err}");
        let preview: Value = serde_json::from_str(&out)?;
        let endpoint_id = preview["data"][0]["pushEndpointId"]
            .as_str()
            .ok_or("push preview omitted endpoint ID")?;
        assert_eq!(preview["data"][0]["remoteTip"], publish_tip.to_string());

        let (code, out, err) =
            fixture.raw(&["files", "-s", "-p", "-b", "origin/main", "tracked.txt"]);
        assert_eq!(code, 0, "push-endpoint file status failed: {out} {err}");
        let status: Value = serde_json::from_str(&out)?;
        assert_eq!(status["data"]["head"], parent.id().to_string());
        assert_eq!(status["data"]["files"][0]["owners"], serde_json::json!([]));
        assert_eq!(status["data"]["remoteTip"], publish_tip.to_string());
        assert_eq!(status["data"]["ahead"], 0);
        assert_eq!(status["data"]["behind"], 1);
        assert_eq!(status["data"]["pushEndpointId"], endpoint_id);
        assert_eq!(status["data"]["files"][0]["remoteExists"], false);
        assert_eq!(status["data"]["files"][0]["matchesRemoteTip"], false);

        let (code, out, err) = fixture.raw(&["stream", "bind", "origin/main"]);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = fixture.raw(&["files", "-s", "-p", "-B", "tracked.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let mut bound = status["data"].clone();
        bound["headState"] = serde_json::json!("present");
        bound["destinationExists"] = serde_json::json!(true);
        assert_eq!(serde_json::from_str::<Value>(&out)?["data"], bound);

        let tracking_tip = local.refname_to_id("refs/remotes/origin/main")?;
        assert_eq!(tracking_tip, parent.id());

        let empty_publish = fixture.base.join("empty-publish.git");
        Repository::init_bare(&empty_publish)?;
        local.remote_set_pushurl(
            "origin",
            Some(empty_publish.to_str().ok_or("empty publish path")?),
        )?;
        let (code, out, err) =
            fixture.raw(&["files", "-s", "-p", "-b", "origin/main", "tracked.txt"]);
        assert_eq!(code, 0, "absent push-tip status failed: {out} {err}");
        let absent: Value = serde_json::from_str(&out)?;
        assert_eq!(absent["data"]["remoteTip"], Value::Null);
        assert_eq!(absent["data"]["ahead"], 1);
        assert_eq!(absent["data"]["behind"], 0);
        assert_eq!(absent["data"]["files"][0]["remoteExists"], false);
        Ok(())
    }

    /// `-b` is a guard, so a plain branch on an unbound stream stops and names the full form.
    #[test]
    fn p5_plain_branch_guard_needs_a_bound_remote() -> TestResult {
        let fixture = OracleFixture::new("p5-plain-branch-guard")?;
        for args in [
            &["push", "-b", "main"][..],
            &["history", "-u", "-b", "main"],
            &["files", "-s", "-p", "-b", "main", "tracked.txt"],
            &["submit", "-p", "-d", "guarded", "-b", "main", "tracked.txt"],
        ] {
            let (code, out, err) = fixture.raw(args);
            assert_eq!(code, 1, "{args:?}: {out} {err}");
            assert!(
                out.contains("-b main needs a bound remote; use -b <remote>/main"),
                "{args:?}: {out} {err}"
            );
        }
        Ok(())
    }

    #[test]
    fn p5_files_push_status_requires_status_mode_and_a_path() -> TestResult {
        let fixture = OracleFixture::new("p5-files-push-status-usage")?;
        for (args, expected) in [
            (&["files", "-p", "tracked.txt"][..], "-p requires -s"),
            (
                &["files", "-s", "-p"][..],
                "files -s requires at least one path/pattern or -T",
            ),
        ] {
            let (code, out, err) = fixture.raw(args);
            assert_eq!(code, 1, "invalid usage succeeded: {out} {err}");
            assert!(out.contains(expected), "expected {expected}: {out} {err}");
        }
        Ok(())
    }

    #[test]
    fn p5_endpoint_lease_resolves_file_urls_in_transport_order() -> TestResult {
        let fixture = OracleFixture::new("p5-file-url")?;
        let local = Repository::open(&fixture.root)?;
        let base = url::Url::from_directory_path(&fixture.base).map_err(|_| "fixture URL")?;
        let child = fixture.base.join("other").join("child");
        fs::create_dir_all(&child)?;
        Repository::init_bare(fixture.base.join("other").join("origin.git"))?;
        let inspect = |path: &str| -> TestResult<String> {
            local.remote_set_pushurl("origin", Some(&format!("{base}{path}")))?;
            let (code, out, err) = fixture.raw(&["push", "-n"]);
            assert_eq!(code, 0, "{out} {err}");
            let preview: Value = serde_json::from_str(&out)?;
            Ok(preview["data"][0]["pushEndpointId"]
                .as_str()
                .ok_or("missing file URL ID")?
                .to_owned())
        };
        let original = inspect("origin.git")?;
        let other = inspect("other/origin.git")?;
        let check_alias = |alias: &str| -> TestResult {
            // Git decodes the path before the filesystem resolves its parent.
            let alias_id = inspect(alias)?;
            let (code, out, _) = fixture.raw(&["push", "-n", "-E", &original]);
            assert!(code == 1 && out.contains("push endpoint mismatch"), "{out}");
            assert_eq!(alias_id, other, "{alias}");
            Ok(())
        };
        check_alias("other%2Fchild/../origin.git")?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&child, fixture.base.join("link"))?;
            check_alias("link/../origin.git")?;
        }
        Ok(())
    }

    #[test]
    fn p5_endpoint_lease_checks_the_rewritten_address_before_contact() -> TestResult {
        let fixture = OracleFixture::new("p5-endpoint-guard")?;
        let local = Repository::open(&fixture.root)?;
        let (code, out, err) = fixture.raw(&["history", "-u"]);
        assert_eq!(code, 0, "{out} {err}");
        let history: Value = serde_json::from_str(&out)?;
        let id = history["data"]["pushEndpointId"]
            .as_str()
            .ok_or("live ID")?;
        let (code, out, _) = fixture.raw(&["submit", "-E", id]);
        assert!(code == 1 && out.contains("-E requires -p"), "{out}");
        for args in [
            &["push", "-E", "none"][..],
            &["submit", "-p", "-E", &"z".repeat(64)],
        ] {
            let (code, out, _) = fixture.raw(args);
            assert!(
                code == 1 && out.contains("-E requires the 64-character hex pushEndpointId"),
                "{out}"
            );
        }

        // An unreachable rewrite must be refused by identity, not by a failed fetch.
        let destination = fixture.base.join("missing.git");
        local.config()?.set_str(
            &format!(
                "url.{}.insteadOf",
                destination.to_str().ok_or("rewrite path")?
            ),
            fixture.origin.to_str().ok_or("original path")?,
        )?;
        let (code, out, _) = fixture.raw(&["push", "-E", id]);
        assert!(code == 1 && out.contains("push endpoint mismatch"), "{out}");
        Repository::init_bare(&destination)?;
        let (code, out, err) = fixture.raw(&["push", "-n"]);
        assert_eq!(code, 0, "{out} {err}");
        let preview: Value = serde_json::from_str(&out)?;
        assert_eq!(
            preview["data"][0]["pushEndpoint"],
            destination.to_string_lossy().as_ref()
        );
        assert_ne!(
            preview["data"][0]["pushEndpointId"]
                .as_str()
                .ok_or("rewritten ID")?,
            id
        );
        Ok(())
    }

    #[test]
    fn p5_push_preview_returns_live_remote_tip() -> TestResult {
        let fixture = OracleFixture::new("p5-push-preview-live-tip")?;
        let (code, stdout, stderr) = fixture.raw(&["push", "-n"]);
        assert_eq!(code, 0, "sd push -n failed: {stdout} {stderr}");
        let output: Value = serde_json::from_str(&stdout)?;
        let remote_tip = output["data"][0]["remoteTip"]
            .as_str()
            .ok_or("push -n preview omitted live remoteTip")?;
        let origin = Repository::open(&fixture.origin)?;
        let expected = origin
            .find_reference("refs/heads/main")?
            .peel_to_commit()?
            .id()
            .to_string();
        assert_eq!(remote_tip, expected);
        for args in [
            &["history", "-u", "-l"][..],
            &["history", "-u", "-r", "none"],
        ] {
            let (code, out, err) = fixture.raw(args);
            assert_eq!(code, 0, "{out} {err}");
            let offline: Value = serde_json::from_str(&out)?;
            assert_eq!(offline["data"].get("pushEndpointId"), Some(&Value::Null));
        }
        Ok(())
    }

    #[test]
    fn p5_doctor_fix_restores_a_damaged_stream_list_so_that_push_works() -> TestResult {
        let fixture = OracleFixture::new("p5-damaged-streams")?;
        let list = fixture.root.join(".sd/streams.json");
        for damage in ["", "{", "[]"] {
            fs::write(&list, damage)?;
            let (code, stdout, _) = fixture.raw(&["doctor"]);
            assert_eq!(code, 1, "{damage:?}: {stdout}");
            assert!(stdout.contains("streams.json"), "{damage:?}: {stdout}");
            assert_eq!(fs::read_to_string(&list)?, damage, "plain doctor wrote");

            let (code, stdout, stderr) = fixture.raw(&["doctor", "fix"]);
            assert_eq!(code, 0, "{damage:?}: {stdout}\n{stderr}");
            fs::write(
                fixture.root.join("tracked.txt"),
                format!("after {damage:?}\n"),
            )?;
            for args in [&["submit", "-d", "after the repair"][..], &["push"]] {
                let (code, stdout, stderr) = fixture.raw(args);
                assert_eq!(code, 0, "{damage:?} {args:?}: {stdout}\n{stderr}");
            }
            let head = |path: &Path| -> TestResult<Option<Oid>> {
                Ok(Repository::open(path)?
                    .find_reference("refs/heads/main")?
                    .target())
            };
            assert_eq!(head(&fixture.origin)?, head(&fixture.root)?, "{damage:?}");
        }
        Ok(())
    }

    #[test]
    fn p5_submit_push_binding_guard() -> TestResult {
        let fixture = OracleFixture::new("p5-submit-push-binding")?;
        fs::write(fixture.root.join("tracked.txt"), PENDING_BYTES)?;
        let (change_code, change_out, change_err) = fixture.raw(&["change", "p5-pending"]);
        assert_eq!(
            change_code, 0,
            "seed pending changelist: {change_out} {change_err}"
        );
        let (assign_code, assign_out, assign_err) =
            fixture.raw(&["assign", "-c", "p5-pending", "tracked.txt"]);
        assert_eq!(
            assign_code, 0,
            "assign pending file: {assign_out} {assign_err}"
        );

        let before = Repository::open(&fixture.root)?
            .head()?
            .peel_to_commit()?
            .id();
        let (code, stdout, stderr) = fixture.raw(&[
            "submit",
            "-d",
            "P5 mismatch",
            "-p",
            "-b",
            "origin/wrong",
            "tracked.txt",
        ]);
        assert_ne!(code, 0, "submit -p -b mismatch unexpectedly succeeded");
        assert!(
            stdout.contains("binding mismatch") || stderr.contains("binding mismatch"),
            "submit mismatch did not report binding mismatch: stdout={stdout} stderr={stderr}"
        );
        let after = Repository::open(&fixture.root)?
            .head()?
            .peel_to_commit()?
            .id();
        assert_eq!(
            after, before,
            "mismatched submit push created a local commit"
        );
        Ok(())
    }

    #[test]
    fn p5_source_guard_checks_local_head_independently_of_remote_lease() -> TestResult {
        let fixture = OracleFixture::new("p5-source-guard")?;
        let local = Repository::open(&fixture.root)?;
        let remote = Repository::open(&fixture.origin)?;
        let base = local.refname_to_id("HEAD")?.to_string();
        fs::write(fixture.root.join("tracked.txt"), PENDING_BYTES)?;
        let stale = "1111111111111111111111111111111111111111";
        for args in [
            &["submit", "-p", "-d", "stale", "-e", &base, "-s", stale][..],
            &["push", "-e", &base, "-s", stale],
        ] {
            let (code, out, _) = fixture.raw(args);
            assert!(code == 1 && out.contains("source HEAD mismatch"), "{out}");
            assert_eq!(local.refname_to_id("HEAD")?.to_string(), base);
            assert_eq!(remote.refname_to_id("refs/heads/main")?.to_string(), base);
        }
        for invalid in ["none", "1234", "0000000000000000000000000000000000000000"] {
            let (code, out, _) = fixture.raw(&["push", "-s", invalid]);
            assert!(code == 1 && out.contains("-s requires"), "{out}");
        }
        let (code, out, _) = fixture.raw(&["submit", "-s", &base, "-d", "no push"]);
        assert!(code == 1 && out.contains("-s requires -p"), "{out}");
        fs::write(fixture.root.join("other.txt"), b"not selected\n")?;
        let (code, out, err) = fixture.raw(&[
            "submit",
            "-p",
            "-d",
            "guarded",
            "-s",
            &base,
            "-e",
            &base,
            "tracked.txt",
        ]);
        assert_eq!(code, 0, "{out} {err}");
        let receipt: Value = serde_json::from_str(&out)?;
        let head = local.refname_to_id("HEAD")?;
        assert_ne!(head.to_string(), base);
        assert_eq!(receipt["data"][0]["push"]["commit"], head.to_string());
        assert_eq!(
            receipt["data"][0]["committedPaths"],
            serde_json::json!(["tracked.txt"])
        );
        assert_eq!(remote.refname_to_id("refs/heads/main")?, head);
        Ok(())
    }

    #[test]
    fn p5_source_guard_stops_publication_for_remaining_chunks() -> TestResult {
        let fixture = OracleFixture::new("p5-guard-chunks")?;
        let local = Repository::open(&fixture.root)?;
        let remote = Repository::open(&fixture.origin)?;
        let base = remote.refname_to_id("refs/heads/main")?;
        let file = fixture.root.join("tracked.txt");
        fs::write(&file, "1\n2\n3\n4\n5\n6\n7\n8\n")?;
        let (code, out, err) = fixture.raw(&["submit", "-d", "seed chunks"]);
        assert_eq!(code, 0, "{out} {err}");
        let parent = local.refname_to_id("HEAD")?.to_string();
        fs::write(&file, "1\ntwo\n3\n4\nfive\n6\n7\n8\n")?;
        for (cl, range) in [("first", "tracked.txt:2-2"), ("other", "tracked.txt:5-5")] {
            let (code, out, err) = fixture.raw(&["chunk", "-c", cl, range]);
            assert_eq!(code, 0, "{out} {err}");
        }
        let (code, out, _) = fixture.raw(&[
            "submit", "-c", "first", "-d", "partial", "-p", "-s", &parent,
        ]);
        let result: Value = serde_json::from_str(&out)?;
        let receipt = &result["detail"]["submit"];
        assert_eq!(
            receipt["remainingOpened"],
            serde_json::json!(["tracked.txt"]),
            "{out}"
        );
        assert_eq!(code, 1);
        assert_eq!(receipt["commit"], local.refname_to_id("HEAD")?.to_string());
        assert_ne!(receipt["commit"], parent);
        assert_eq!(remote.refname_to_id("refs/heads/main")?, base);
        Ok(())
    }

    #[test]
    fn p5_failed_push_keeps_structured_local_receipt() -> TestResult {
        let fixture = OracleFixture::new("p5-local-receipt")?;
        let local = Repository::open(&fixture.root)?;
        let base = local.refname_to_id("HEAD")?;
        let (code, out, err) = fixture.raw(&["config", "set", "push.blocked", "true"]);
        assert_eq!(code, 0, "{out} {err}");
        fs::write(fixture.root.join("tracked.txt"), PENDING_BYTES)?;
        let (code, out, _) = fixture.raw(&["submit", "-p", "-d", "local only", "tracked.txt"]);
        let result: Value = serde_json::from_str(&out)?;
        let head = local.refname_to_id("HEAD")?;
        assert_eq!(
            result["detail"]["submit"]["commit"],
            head.to_string(),
            "{out}"
        );
        assert_ne!(head, base);
        assert_eq!(code, 1);
        assert_eq!(result["ok"], false);
        assert!(out.contains("push.blocked=true"));
        assert_eq!(
            result["detail"]["submit"]["parents"],
            serde_json::json!([base.to_string()])
        );
        assert_eq!(
            Repository::open(&fixture.origin)?.refname_to_id("refs/heads/main")?,
            base
        );
        Ok(())
    }

    #[test]
    fn p5_guarded_case_move_matches_published_tree() -> TestResult {
        let fixture = OracleFixture::new("p5-case-move")?;
        let (code, out, err) = fixture.raw(&["stream", "bind", "origin/main"]);
        assert_eq!(code, 0, "{out} {err}");
        let origin = Repository::open(&fixture.origin)?;
        let tip = origin.refname_to_id("refs/heads/main")?;
        let (code, out, err) = fixture.raw(&["move", "tracked.txt", "TRACKED.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let list = fixture.root.join("paths.txt");
        fs::write(&list, "TRACKED.txt\n")?;
        let (code, out, err) = fixture.raw(&["submit", "-p", "-n", "-T", "paths.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let partial: Value = serde_json::from_str(&out)?;
        assert_eq!(partial["data"]["files"][0]["status"], "refused");
        assert_eq!(partial["data"]["files"][0]["source"], "tracked.txt");
        fs::write(&list, "tracked.txt\nTRACKED.txt\n")?;
        let (code, out, err) = fixture.raw(&["submit", "-p", "-n", "-T", "paths.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let complete: Value = serde_json::from_str(&out)?;
        assert_eq!(complete["data"]["files"][0]["destination"], "TRACKED.txt");
        assert_eq!(
            complete["data"]["files"]
                .as_array()
                .ok_or("move members")?
                .len(),
            2
        );
        let token = complete["data"]["approvalToken"]
            .as_str()
            .ok_or("approval")?;
        let (code, out, err) = fixture.raw(&[
            "submit",
            "-d",
            "change case",
            "-p",
            "-s",
            &tip.to_string(),
            "-e",
            &tip.to_string(),
            "-T",
            "paths.txt",
            "-A",
            token,
        ]);
        assert_eq!(code, 0, "{out} {err}");
        let result: Value = serde_json::from_str(&out)?;
        let receipt = &result["data"][0];
        assert_eq!(
            receipt["caseOnlyMoves"],
            serde_json::json!([{"before":"tracked.txt", "after":"TRACKED.txt"}]),
        );
        let published = origin.find_reference("refs/heads/main")?.peel_to_commit()?;
        assert_eq!(receipt["commit"], published.id().to_string());
        let tree = published.tree()?;
        assert_eq!(
            tree.get_name("TRACKED.txt").ok_or("destination")?.id(),
            origin
                .find_commit(tip)?
                .tree()?
                .get_name("tracked.txt")
                .ok_or("source")?
                .id()
        );
        assert!(tree.get_name("tracked.txt").is_none());
        Ok(())
    }

    #[test]
    fn p5_guarded_local_receive_hook_rejects_submit_and_retry() -> TestResult {
        let fixture = OracleFixture::new("p5-local-receive")?;
        let local = Repository::open(&fixture.root)?;
        let origin = Repository::open(&fixture.origin)?;
        let tip = origin.refname_to_id("refs/heads/main")?;
        let hook = origin.path().join("hooks").join("pre-receive");
        fs::create_dir_all(hook.parent().ok_or("hook directory")?)?;
        fs::write(&hook, b"#!/bin/sh\necho rejected-by-receive >&2\nexit 1\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
        }
        fs::write(fixture.root.join("tracked.txt"), PENDING_BYTES)?;
        let (code, out, err) = fixture.raw(&[
            "submit",
            "-d",
            "guarded receive",
            "-p",
            "-e",
            &tip.to_string(),
            "tracked.txt",
        ]);
        assert_eq!(code, 1, "{out} {err}");
        let receipt: Value = serde_json::from_str(&out)?;
        let commit = local.refname_to_id("HEAD")?;
        assert_ne!(commit, tip);
        assert_eq!(receipt["detail"]["submit"]["commit"], commit.to_string());
        assert!(out.contains("rejected-by-receive"), "{out} {err}");
        assert_eq!(origin.refname_to_id("refs/heads/main")?, tip);
        let (code, out, err) = fixture.raw(&["push", "-s", &commit.to_string()]);
        assert_eq!(code, 1, "{out} {err}");
        assert!(out.contains("rejected-by-receive"), "{out} {err}");
        assert_eq!(origin.refname_to_id("refs/heads/main")?, tip);
        fs::remove_file(hook)?;
        let (code, out, err) =
            fixture.raw(&["push", "-e", &tip.to_string(), "-s", &commit.to_string()]);
        assert_eq!(code, 0, "{out} {err}");
        assert_eq!(origin.refname_to_id("refs/heads/main")?, commit);
        Ok(())
    }

    #[test]
    fn p5_submit_leased_push_reuses_prefetched_lease() -> TestResult {
        let fixture = OracleFixture::new("p5-submit-leased-push-reuse")?;
        fs::write(fixture.root.join("tracked.txt"), PENDING_BYTES)?;
        let origin_tip = Repository::open(&fixture.origin)?
            .find_reference("refs/heads/main")?
            .peel_to_commit()?
            .id()
            .to_string();
        let (code, stdout, stderr) = fixture.raw(&[
            "submit",
            "-d",
            "P5 leased push",
            "-p",
            "-e",
            &origin_tip,
            "-b",
            "origin/main",
            "tracked.txt",
        ]);
        assert_eq!(code, 0, "leased submit -p failed: {stdout} {stderr}");
        let output: Value = serde_json::from_str(&stdout)?;
        let committed = output["data"][0]["commit"]
            .as_str()
            .ok_or("submit -p missing commit")?;
        assert_eq!(
            output["data"][0]["push"]["remoteTip"].as_str(),
            Some(committed)
        );
        let new_origin_tip = Repository::open(&fixture.origin)?
            .find_reference("refs/heads/main")?
            .peel_to_commit()?
            .id()
            .to_string();
        assert_eq!(new_origin_tip, committed);

        // Exercise multi-commit packfile creation with parallel packbuilder and lease validation.
        fs::write(fixture.root.join("tracked.txt"), b"p5-multi-commit-1\n")?;
        let (code, stdout, stderr) = fixture.raw(&["submit", "-d", "P5 local 1", "tracked.txt"]);
        assert_eq!(code, 0, "local submit 1 failed: {stdout} {stderr}");
        fs::write(fixture.root.join("tracked.txt"), b"p5-multi-commit-2\n")?;
        let (code, stdout, stderr) = fixture.raw(&[
            "submit",
            "-d",
            "P5 multi-commit leased push",
            "-p",
            "-e",
            &new_origin_tip,
            "-b",
            "origin/main",
            "tracked.txt",
        ]);
        assert_eq!(
            code, 0,
            "multi-commit leased push failed: {stdout} {stderr}"
        );
        let output2: Value = serde_json::from_str(&stdout)?;
        let committed2 = output2["data"][0]["commit"]
            .as_str()
            .ok_or("second submit -p missing commit")?;
        let final_origin_tip = Repository::open(&fixture.origin)?
            .find_reference("refs/heads/main")?
            .peel_to_commit()?
            .id()
            .to_string();
        assert_eq!(final_origin_tip, committed2);

        let (code, stdout, stderr) =
            fixture.raw(&["files", "-s", "-u", "-b", "origin/main", "tracked.txt"]);
        assert_eq!(code, 0, "files -s -u -b failed: {stdout} {stderr}");
        let status_output: Value = serde_json::from_str(&stdout)?;
        assert_eq!(
            status_output["data"][0]["matchesRemoteTip"],
            Value::Bool(true)
        );
        Ok(())
    }
}

mod p6 {
    use super::*;
    use soda_rs::dpk::{
        read_archive, write_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord,
    };

    const LAW_PACK: &str = "P6-PACK-VERIFIABLE";
    const LAW_SHELF: &str = "P6-SHELF-EXACT";
    const LAW_LABEL: &str = "P6-LABEL-TAG";
    const SHELF_BYTES: &[u8] = b"p6-shelf\n";

    /// Returns executable laws for P6 packs, shelves, and labels.
    pub fn laws() -> Vec<Law> {
        vec![
            law(
                LAW_PACK,
                "P6",
                "pack writes a verifiable DPK archive without losing pending changes.",
                "src/pack/dpk.rs and src/workflows/dpk_ops/mod.rs",
                &[
                    "pack and apply stay within the fixture worktree",
                    "archive records must be readable",
                ],
            ),
            law(
                LAW_SHELF,
                "P6",
                "shelf save moves pending work to .sd/shelves and restore returns exact bytes.",
                "src/pack/shelf.rs and src/ops/shelf_restore.rs",
                &[
                    "default changelist",
                    "exact file bytes and one shelf archive",
                ],
            ),
            law(
                LAW_LABEL,
                "P6",
                "label creates and labels lists a real Git tag.",
                "src/cli/dispatch.rs",
                &["label name must be unique", "tag remains in refs/tags"],
            ),
        ]
    }

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    pub struct P6State {
        pending: bool,
        packed: bool,
        shelf_saved: bool,
        shelf_restored: bool,
        restored_bytes: Option<&'static [u8]>,
        applied: bool,
        labeled: bool,
    }

    impl P6State {
        fn initial() -> Self {
            Self {
                pending: false,
                packed: false,
                shelf_saved: false,
                shelf_restored: false,
                restored_bytes: None,
                applied: false,
                labeled: false,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum P6Action {
        AssignPending,
        Pack,
        Apply,
        ShelfSave,
        ShelfList,
        ShelfShow,
        ShelfRestore,
        ShelfDelete,
        Label,
        Labels,
    }

    /// Supplies an independent bounded P6 pack and shelf state machine.
    pub struct P6Model {
        broken: bool,
    }

    impl StateMachine for P6Model {
        type State = P6State;
        type Action = P6Action;

        fn initial_states(&self) -> Vec<Self::State> {
            vec![P6State::initial()]
        }

        fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
            let mut actions = vec![P6Action::ShelfList, P6Action::Labels];
            if !state.pending {
                actions.push(P6Action::AssignPending);
            } else {
                actions.push(P6Action::Pack);
                actions.push(P6Action::Apply);
            }
            if state.packed {
                actions.push(P6Action::ShelfSave);
            }
            if state.shelf_saved {
                actions.push(P6Action::ShelfShow);
                actions.push(P6Action::ShelfRestore);
                actions.push(P6Action::ShelfDelete);
            }
            actions.push(P6Action::Label);
            actions
        }

        fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
            let mut next = state.clone();
            match action {
                P6Action::AssignPending => next.pending = true,
                P6Action::Pack => next.packed = next.pending,
                P6Action::Apply => next.applied = true,
                P6Action::ShelfSave if next.pending => {
                    next.shelf_saved = true;
                    next.pending = false;
                }
                P6Action::ShelfSave => {}
                P6Action::ShelfList | P6Action::ShelfShow => {}
                P6Action::ShelfRestore if next.shelf_saved => {
                    next.shelf_restored = true;
                    next.restored_bytes = if self.broken {
                        Some(b"wrong\n")
                    } else {
                        Some(SHELF_BYTES)
                    };
                    next.pending = true;
                }
                P6Action::ShelfRestore => {}
                P6Action::ShelfDelete if next.shelf_saved => next.shelf_saved = false,
                P6Action::ShelfDelete => {}
                P6Action::Label => next.labeled = true,
                P6Action::Labels => {}
            }
            next
        }

        fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
            let mut violations = Vec::new();
            if state.shelf_restored && state.restored_bytes != Some(SHELF_BYTES) {
                violations.push(LawViolation {
                    law_id: LAW_SHELF.to_owned(),
                    detail: "shelf restore did not recover exact bytes".to_owned(),
                    step_index,
                });
            }
            violations
        }
    }

    #[test]
    fn p6_spec_bfs_and_calibration() {
        let laws = laws();
        assert_eq!(laws.len(), 3);
        assert!(laws.iter().all(|law| !law.authority.is_empty()));
        let valid = P6Model { broken: false };
        let report = explore_bfs(&valid, 96, 8).expect("P6 BFS must find no violation");
        assert!(report.visited_states > 0);

        let broken = P6Model { broken: true };
        assert_calibration_fails("p6-broken-shelf-calibration", LAW_SHELF, || {
            explore_bfs(&broken, 96, 8)
                .map(|_| ())
                .map_err(|error| error.violation)
        });
    }

    #[derive(Clone, Debug)]
    struct P6Observed {
        code: i32,
        stdout: String,
        stderr: String,
        shelf_id: Option<String>,
        action: P6Action,
        writes: Vec<WriteEvent>,
    }

    struct P6OracleDriver<'a> {
        fixture: &'a OracleFixture,
        shelf_id: Option<String>,
        tracker: RefCell<ReachabilityTracker>,
    }

    impl OracleDriver for P6OracleDriver<'_> {
        type ModelState = P6State;
        type Action = P6Action;
        type Observed = P6Observed;

        fn reset(&mut self) {
            self.shelf_id = None;
            *self.tracker.get_mut() = ReachabilityTracker::new();
        }

        fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action) {
            let model = P6Model { broken: false };
            *model_state = model.step(model_state, action);
        }

        fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
            let before = snapshot_tree_digests(&self.fixture.root).expect("P6 pre-action snapshot");
            let previous_shelf = self.shelf_id.clone();
            let (code, stdout, stderr) = match action {
                P6Action::AssignPending => {
                    fs::write(self.fixture.root.join("tracked.txt"), SHELF_BYTES)
                        .expect("P6 pending edit");
                    let result = self.fixture.raw(&["change", "p6-shelf"]);
                    if result.0 == 0 {
                        self.fixture
                            .raw(&["assign", "-c", "p6-shelf", "tracked.txt"])
                    } else {
                        result
                    }
                }
                P6Action::Pack => {
                    let output = self.fixture.base.join("p6-golden.dpk");
                    self.fixture.raw(&[
                        "pack",
                        "p6-shelf",
                        "-o",
                        output.to_str().expect("P6 archive path"),
                    ])
                }
                P6Action::Apply => {
                    let record = DpkRecord::new(
                        0,
                        DpkAction::Add,
                        DpkFileType::Text,
                        "//depot/applied.txt".to_owned(),
                        0,
                        "//depot/applied.txt".to_owned(),
                        soda_rs::dpk::DpkPayloads::new(None, Some(b"applied\n".to_vec()), None),
                    );
                    let manifest = DpkManifest::new(
                        "p6-golden",
                        "Soda Oracle",
                        "p6-golden",
                        1_700_000_010,
                        Vec::new(),
                        vec![record],
                    );
                    let archive = self.fixture.base.join("p6-applied.dpk");
                    if let Err(error) = write_archive(&archive, &manifest) {
                        panic!("P6 generated DPK failed: {error}");
                    }
                    self.fixture.raw(&[
                        "apply",
                        archive.to_str().expect("P6 apply archive path"),
                        "-c",
                        "applied",
                    ])
                }
                P6Action::ShelfSave => {
                    let result = self.fixture.raw(&["shelf", "save", "p6-shelf"]);
                    if result.0 == 0 {
                        if let Ok(envelope) = serde_json::from_str::<Value>(&result.1) {
                            self.shelf_id = envelope["data"][0]["id"].as_str().map(str::to_owned);
                        }
                    }
                    result
                }
                P6Action::ShelfList => self.fixture.raw(&["shelf", "list"]),
                P6Action::ShelfShow | P6Action::ShelfRestore | P6Action::ShelfDelete => {
                    if let Some(id) = &previous_shelf {
                        let result = match action {
                            P6Action::ShelfShow => self.fixture.raw(&["shelf", "show", id]),
                            P6Action::ShelfRestore => {
                                self.fixture.raw(&["shelf", "restore", id, "-p"])
                            }
                            _ => self.fixture.raw(&["shelf", "delete", id]),
                        };
                        if result.0 == 0 && *action == P6Action::ShelfDelete {
                            self.shelf_id = None;
                        }
                        result
                    } else {
                        (1, String::new(), "P6 shelf id missing".to_owned())
                    }
                }
                P6Action::Label => self.fixture.raw(&["label", "p6-golden"]),
                P6Action::Labels => self.fixture.raw(&["labels"]),
            };
            let after = snapshot_tree_digests(&self.fixture.root).expect("P6 post-action snapshot");
            P6Observed {
                code,
                stdout,
                stderr,
                shelf_id: if *action == P6Action::ShelfSave {
                    self.shelf_id.clone()
                } else {
                    previous_shelf
                },
                action: *action,
                writes: diff_tree_digests(&before, &after),
            }
        }

        fn check_step(
            &self,
            model_state: &Self::ModelState,
            observed: &Self::Observed,
        ) -> Result<(), LawViolation> {
            use P6Action::*;
            use WriteEvent::{Created, Deleted, Modified};

            let law_id = match observed.action {
                AssignPending | Pack | Apply => LAW_PACK,
                Label | Labels => LAW_LABEL,
                _ => LAW_SHELF,
            };
            require(
                law_id,
                observed.code == 0,
                format_args!(
                    "{:?} failed: {}\n{}",
                    observed.action, observed.stdout, observed.stderr
                ),
            )?;
            let mut tracker = self.tracker.borrow_mut();
            let expected_write = |event| require_write(law_id, &observed.writes, event);
            let shelf_path = || {
                let id = observed
                    .shelf_id
                    .as_deref()
                    .ok_or_else(|| violation(LAW_SHELF, "missing shelf id"))?;
                Ok::<_, LawViolation>(format!(".sd/shelves/{id}.dpk"))
            };
            match observed.action {
                AssignPending => expected_write(Modified("tracked.txt".into()))?,
                Pack => {
                    let archive = read_archive(&self.fixture.base.join("p6-golden.dpk"))
                        .map_err(|error| violation(law_id, error))?;
                    require(
                        law_id,
                        matches!(archive.manifest.records.as_slice(), [record]
                        if record.depot_path == "//depot/tracked.txt" && record.changed.as_deref() == Some(SHELF_BYTES)),
                        "pack must contain exactly the pending tracked.txt bytes",
                    )?;
                    require_clean_worktree(law_id, &observed.writes)?;
                    tracker.record_law(LAW_PACK);
                }
                Apply => {
                    expected_write(Created("applied.txt".into()))?;
                    require(
                        law_id,
                        fs::read(self.fixture.root.join("applied.txt"))
                            .ok()
                            .as_deref()
                            == Some(b"applied\n"),
                        "apply did not materialize the DPK bytes",
                    )?;
                }
                ShelfSave => {
                    expected_write(Created(shelf_path()?))?;
                    tracker.record_branch("P6-shelf-save");
                }
                ShelfRestore => {
                    require(
                        law_id,
                        fs::read(self.fixture.root.join("tracked.txt"))
                            .ok()
                            .as_deref()
                            == Some(SHELF_BYTES),
                        "shelf restore changed exact tracked.txt bytes",
                    )?;
                    expected_write(Modified("tracked.txt".into()))?;
                    tracker.record_law(LAW_SHELF);
                }
                ShelfDelete => {
                    expected_write(Deleted(shelf_path()?))?;
                    tracker.record_branch("P6-shelf-delete");
                }
                ShelfList | ShelfShow => {
                    require_clean_worktree(law_id, &observed.writes)?;
                    tracker.record_branch(if observed.action == ShelfList {
                        "P6-shelf-list"
                    } else {
                        "P6-shelf-show"
                    });
                }
                Label => expected_write(Created(".git/refs/tags/p6-golden".into()))?,
                Labels => {
                    require_clean_worktree(law_id, &observed.writes)?;
                    let value: Value = serde_json::from_str(&observed.stdout)
                        .map_err(|error| violation(law_id, error))?;
                    require(
                        law_id,
                        value["data"][0]["label"] == "p6-golden",
                        "labels did not list the created tag",
                    )?;
                    tracker.record_law(LAW_LABEL);
                }
            }
            if model_state.shelf_saved {
                require(
                    LAW_SHELF,
                    self.fixture.root.join(shelf_path()?).is_file(),
                    "shelf archive did not persist",
                )?;
            }
            Ok(())
        }
    }

    #[test]
    fn p6_sidequest_oracle_merge_review_matches_the_saved_payload() -> TestResult {
        let fixture = OracleFixture::new("p6-sidequest-review")?;
        let run = |args: &[&str]| -> TestResult<Value> {
            let (code, out, err) = fixture.raw(args);
            assert_eq!(code, 0, "{args:?}: {out}{err}");
            Ok(serde_json::from_str::<Value>(&out)?["data"].clone())
        };
        let start = run(&[
            "-g",
            "sidequest.integrationMode=merge",
            "sidequest",
            "start",
            "saved",
            "-s",
            "off",
        ])?;
        let child = Path::new(start[0]["path"].as_str().ok_or("child path")?);
        fs::write(child.join("tracked.txt"), b"child\n")?;
        fs::write(fixture.root.join("tracked.txt"), b"caller\n")?;
        let live = run(&["diff", "-s", "saved", "-v", "full"])?;
        let archive = fixture.base.join("saved.dpk");
        let path = archive.to_str().ok_or("archive path")?;
        run(&["pack", "-s", "saved", "-o", path])?;
        let saved = run(&["diff", "-p", path, "-v", "full"])?;
        let manifest = read_archive(&archive)?.manifest;
        assert_eq!(live[0]["base"], manifest.provenance["sourceBase"]);
        assert!(matches!(manifest.records.as_slice(), [record]
            if record.orig.as_deref() == Some(b"base\n") && record.changed.as_deref() == Some(b"child\n")));
        assert_eq!(live[1]["oldContent"], "base\n");
        assert_eq!(live[1]["newContent"], "child\n");
        for field in ["path", "action", "diff"] {
            assert_eq!(live[1][field], saved[1][field], "{field}");
        }
        assert_eq!(fs::read(fixture.root.join("tracked.txt"))?, b"caller\n");
        Ok(())
    }

    #[test]
    fn p6_branch_pack_uses_live_common_base_without_publishing_or_importing_remote_edits(
    ) -> TestResult {
        let fixture = OracleFixture::new("p6-outgoing")?;
        let output = fixture.base.join("outgoing.dpk");
        let args = ["pack", "-u", "-o", output.to_str().ok_or("archive path")?];
        let (code, out, err) = fixture.raw(&args);
        assert_eq!(code, 1, "{out} {err}");
        assert!(out.contains("-r <rev>"), "{out}");
        assert!(!output.exists());
        let (code, out, err) = fixture.raw(&["stream", "bind", "origin/main"]);
        assert_eq!(code, 0, "{out} {err}");
        let remote = Repository::open_bare(&fixture.origin)?;
        let base = remote.head()?.peel_to_commit()?;
        let mut tree = remote.treebuilder(Some(&base.tree()?))?;
        tree.insert("only-remote.txt", remote.blob(b"remote")?, 0o100644)?;
        let author = base.author();
        let tip = remote.commit(
            Some("HEAD"),
            &author,
            &author,
            "remote",
            &remote.find_tree(tree.write()?)?,
            &[&base],
        )?;
        fs::write(fixture.root.join("tracked.txt"), b"local\n")?;
        let (code, out, err) = fixture.raw(&["assign", "-c", "default", "tracked.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = fixture.raw(&["submit", "-c", "default", "-d", "local"]);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = fixture.raw(&args);
        assert_eq!(code, 0, "{out} {err}");
        let manifest = read_archive(&output)?.manifest;
        assert_eq!(manifest.provenance["sourceBase"], base.id().to_string());
        assert_eq!(manifest.provenance["sourceOriginHead"], tip.to_string());
        assert_eq!(remote.head()?.target(), Some(tip));
        assert!(matches!(manifest.records.as_slice(), [record]
            if record.changed.as_deref() == Some(b"local\n") && record.orig.as_deref() == Some(b"base\n")));
        Ok(())
    }

    #[test]
    fn p6_branch_pack_keeps_a_committed_delete_when_an_ignored_copy_exists() -> TestResult {
        let fixture = OracleFixture::new("p6-ignored")?;
        let path = fixture.root.join("tracked.txt");
        fs::remove_file(&path)?;
        for args in [
            &["assign", "-c", "default", "tracked.txt"][..],
            &["submit", "-c", "default", "-d", "delete"],
        ] {
            let (code, out, err) = fixture.raw(args);
            assert_eq!(code, 0, "{out} {err}");
        }
        let exclude = fixture.root.join(".git/info/exclude");
        let mut rules = fs::read(&exclude)?;
        rules.extend_from_slice(b"\ntracked.txt\n");
        fs::write(exclude, rules)?;
        fs::write(&path, b"ignored replacement\n")?;
        let output = fixture.base.join("delete.dpk");
        let (code, out, err) = fixture.raw(&[
            "pack",
            "-u",
            "-r",
            "HEAD~1",
            "-o",
            output.to_str().ok_or("archive path")?,
        ]);
        assert_eq!(code, 0, "{out} {err}");
        let archive = read_archive(&output)?;
        assert!(
            matches!(archive.manifest.records.as_slice(), [record]
            if record.action == DpkAction::Delete && record.changed.is_none() && record.orig.as_deref() == Some(b"base\n")),
            "{:?}",
            archive.manifest.records
        );
        assert_eq!(fs::read(path)?, b"ignored replacement\n");
        Ok(())
    }

    #[test]
    fn p6_branch_pack_refuses_keep_local_removals() -> TestResult {
        let fixture = OracleFixture::new("p6-untrack")?;
        fs::write(fixture.root.join(".gitignore"), b"tracked.txt\n")?;
        let (code, out, err) = fixture.raw(&["remove", "-u", "tracked.txt"]);
        assert_eq!(code, 0, "{out} {err}");
        let output = fixture.base.join("untrack.dpk");
        let (code, out, err) = fixture.raw(&[
            "pack",
            "-u",
            "-r",
            "HEAD",
            "-o",
            output.to_str().ok_or("archive path")?,
        ]);
        assert_eq!(code, 1, "{out} {err}");
        assert!(out.contains("keep-local"), "{out}");
        assert!(!output.exists());
        Ok(())
    }

    /// A pack without lines that its changelist owned must not report success.
    #[test]
    fn p6_changelist_pack_refuses_to_omit_edited_lines() -> TestResult {
        let fixture = OracleFixture::new("p6-edited-hunk")?;
        let path = fixture.root.join("tracked.txt");
        let (code, out, err) = fixture.raw(&["init"]);
        assert_eq!(code, 0, "{out} {err}");
        fs::write(&path, b"owned\n")?;
        let assign = ["chunk", "-c", "one", "tracked.txt:1-1"];
        assert_eq!(fixture.raw(&assign).0, 0);
        fs::write(&path, b"owned\nedited later\n")?;
        let output = fixture.base.join("one.dpk");
        let args = ["pack", "one", "-o", output.to_str().ok_or("archive path")?];
        let (code, out, err) = fixture.raw(&args);
        assert_eq!(code, 1, "{out} {err}");
        assert!(out.contains("1-2 (one)"), "must name the lines: {out}");
        assert!(!output.exists());
        assert_eq!(fixture.raw(&assign).0, 0);
        let (code, out, err) = fixture.raw(&args);
        assert_eq!(code, 0, "{out} {err}");
        assert!(output.exists());
        Ok(())
    }

    fn status_files(fixture: &OracleFixture) -> TestResult<Vec<(String, String, Value)>> {
        let status = shelf_ok(fixture, &["status"])?;
        let files = status["data"]["files"].as_array().ok_or("status files")?;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        Ok(files
            .iter()
            .map(|file| {
                (
                    text(&file["action"]),
                    text(&file["path"]),
                    file["oldPath"].clone(),
                )
            })
            .collect())
    }

    fn shelf_ok(fixture: &OracleFixture, args: &[&str]) -> TestResult<Value> {
        let (code, stdout, stderr) = fixture.raw(args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        Ok(serde_json::from_str(&stdout)?)
    }

    /// A shelf keeps a rename as one rename, also through an edit of the old file in HEAD.
    #[test]
    fn p6_shelf_keeps_a_rename() -> TestResult {
        let body = (1..30)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        for (label, edit, incoming) in [
            ("plain", "", ""),
            ("edited", "mine\n", ""),
            ("edited on both sides", "mine\n", "other\n"),
        ] {
            let fixture = OracleFixture::new("p6-shelf-rename")?;
            fs::write(fixture.root.join("tracked.txt"), &body)?;
            shelf_ok(&fixture, &["submit", "-d", "body"])?;
            shelf_ok(&fixture, &["move", "tracked.txt", "moved/renamed.txt"])?;
            let moved = fixture.root.join("moved/renamed.txt");
            fs::write(&moved, format!("{body}{edit}"))?;
            let before = status_files(&fixture)?;
            assert_eq!(before[0].0, "move", "{label}: {before:?}");

            let saved = shelf_ok(&fixture, &["shelf", "save", "default"])?;
            assert_eq!(saved["data"][0]["fileCount"], 1, "{label}: {saved}");
            assert_eq!(fs::read_to_string(fixture.root.join("tracked.txt"))?, body);
            assert!(!moved.exists(), "{label}");
            assert_eq!(status_files(&fixture)?, [], "{label}");
            let shown = shelf_ok(&fixture, &["shelf", "show"])?;
            assert_eq!(shown["data"][0]["action"], "move", "{label}: {shown}");
            assert_eq!(
                shown["data"][0]["oldPath"], "tracked.txt",
                "{label}: {shown}"
            );

            if !incoming.is_empty() {
                fs::write(
                    fixture.root.join("tracked.txt"),
                    format!("{incoming}{body}"),
                )?;
                shelf_ok(&fixture, &["submit", "-d", "incoming"])?;
            }
            shelf_ok(&fixture, &["shelf", "restore"])?;
            assert_eq!(status_files(&fixture)?, before, "{label}");
            let text = fs::read_to_string(&moved)?;
            assert_eq!(text, format!("{incoming}{body}{edit}"), "{label}");
            assert!(!fixture.root.join("tracked.txt").exists(), "{label}");
        }
        Ok(())
    }

    /// The old path has new content, so a shelf of the rename alone would drop or mix it.
    #[test]
    fn p6_shelf_save_refuses_a_rename_with_a_new_file_at_the_old_path() -> TestResult {
        let fixture = OracleFixture::new("p6-shelf-rename-reused")?;
        shelf_ok(&fixture, &["move", "tracked.txt", "renamed.txt"])?;
        fs::write(fixture.root.join("tracked.txt"), "new work\n")?;
        let before = status_files(&fixture)?;
        let (code, stdout, _) = fixture.raw(&["shelf", "save", "default"]);
        assert_eq!(code, 1, "{stdout}");
        assert!(stdout.contains("tracked.txt exists again"), "{stdout}");
        assert_eq!(status_files(&fixture)?, before);
        let text = fs::read_to_string(fixture.root.join("tracked.txt"))?;
        assert_eq!(text, "new work\n");
        Ok(())
    }

    /// Each side changed the same path after the save. Restore must report a conflict and keep both
    /// versions reachable. Before, it took one version and reported success.
    #[test]
    fn p6_shelf_restore_reports_every_kind_of_conflict() -> TestResult {
        type Bytes = Option<&'static [u8]>;
        let cases: [(&str, Bytes, Bytes, Bytes); 6] = [
            (
                "text edits",
                Some(b"base\n"),
                Some(b"shelf\n"),
                Some(b"head\n"),
            ),
            ("two additions", None, Some(b"shelf\n"), Some(b"head\n")),
            ("shelved delete", Some(b"base\n"), None, Some(b"head\n")),
            ("shelved edit", Some(b"base\n"), Some(b"shelf\n"), None),
            (
                "binary edits",
                Some(b"\0base"),
                Some(b"\0shelf"),
                Some(b"\0head"),
            ),
            ("binary delete", Some(b"\0base"), None, Some(b"\0head")),
        ];
        for (label, base, shelf, head) in cases {
            for (side, expected) in [("mine", shelf), ("other", head)] {
                let fixture = OracleFixture::new("p6-shelf-conflict")?;
                let path = fixture.root.join("file.dat");
                let put = |bytes: Bytes| match bytes {
                    Some(bytes) => fs::write(&path, bytes),
                    None if path.exists() => fs::remove_file(&path),
                    None => Ok(()),
                };
                put(base)?;
                if base.is_some() {
                    shelf_ok(&fixture, &["submit", "-d", "base"])?;
                }
                put(shelf)?;
                shelf_ok(&fixture, &["shelf", "save", "default"])?;
                put(head)?;
                shelf_ok(&fixture, &["submit", "-d", "head"])?;
                shelf_ok(&fixture, &["shelf", "restore"])?;
                let conflicts = shelf_ok(&fixture, &["conflicts"])?;
                assert_eq!(
                    conflicts["data"][0]["path"], "file.dat",
                    "{label}: {conflicts}"
                );
                shelf_ok(&fixture, &["resolve", "file.dat", "-r", side])?;
                assert_eq!(fs::read(&path).ok().as_deref(), expected, "{label} {side}");
                let left = shelf_ok(&fixture, &["conflicts"])?;
                assert_eq!(left["data"], json!([]), "{label} {side}");
                let opened = status_files(&fixture)?.len();
                assert_eq!(opened, usize::from(side == "mine"), "{label} {side}");
            }
        }
        Ok(())
    }

    #[test]
    fn p6_branch_pack_refuses_to_drop_staged_only_bytes() -> TestResult {
        let fixture = OracleFixture::new("p6-staged")?;
        let path = fixture.root.join("tracked.txt");
        let repository = Repository::open(&fixture.root)?;
        let mut index = repository.index()?;
        fs::write(&path, b"staged only\n")?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        fs::write(&path, b"base\n")?;
        let before = fs::read(repository.path().join("index"))?;
        let output = fixture.base.join("lost.dpk");
        let (code, out, err) = fixture.raw(&[
            "pack",
            "-u",
            "-r",
            "HEAD",
            "-o",
            output.to_str().ok_or("archive path")?,
        ]);
        assert_eq!(code, 1, "{out} {err}");
        assert!(out.contains("staged-and-worktree"), "{out}");
        assert_eq!(fs::read(repository.path().join("index"))?, before);
        assert!(!output.exists());
        Ok(())
    }

    /// A checkout writes CRLF for this file, so its bytes differ from its staged content without an
    /// edit. Only a real edit makes the staged and the worktree content different.
    #[test]
    fn p6_staged_file_in_checkout_form_has_no_worktree_edit() -> TestResult {
        let fixture = OracleFixture::new("p6-staged-form")?;
        let repository = Repository::open(&fixture.root)?;
        fs::write(
            fixture.root.join(".gitattributes"),
            b"tracked.txt text eol=crlf\n",
        )?;
        let mut index = repository.index()?;
        let mut entry = index.get_path(Path::new("tracked.txt"), 0).ok_or("entry")?;
        entry.id = repository.blob(b"staged\n")?;
        entry.file_size = 7;
        entry.mtime = git2::IndexTime::new(1, 0);
        index.add(&entry)?;
        index.write()?;
        for (content, expected) in [
            (&b"staged\r\n"[..], "staged"),
            (&b"edited\r\n"[..], "staged-and-worktree"),
        ] {
            fs::write(fixture.root.join("tracked.txt"), content)?;
            let (_, stdout, stderr) = fixture.raw(&["doctor"]);
            let envelope: Value = serde_json::from_str(&stdout)?;
            let issue = envelope["data"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|record| record["name"] == "git-index-staged")
                .ok_or_else(|| format!("{stdout}{stderr}"))?;
            assert_eq!(issue["issueKind"], expected, "{issue}");
        }
        Ok(())
    }

    #[test]
    fn p6_oracle_write_trace() -> TestResult {
        let fixture = OracleFixture::new("p6")?;
        let mut driver = P6OracleDriver {
            fixture: &fixture,
            shelf_id: None,
            tracker: RefCell::default(),
        };
        let actions = vec![
            P6Action::AssignPending,
            P6Action::Pack,
            P6Action::ShelfSave,
            P6Action::ShelfList,
            P6Action::ShelfShow,
            P6Action::Apply,
            P6Action::ShelfRestore,
            P6Action::Label,
            P6Action::Labels,
            P6Action::ShelfDelete,
        ];
        run_history(&mut driver, P6State::initial(), &actions)
            .map_err(|violation| format!("{violation:?}"))?;

        driver.tracker.borrow().assert_all_reached(&[
            LAW_PACK,
            LAW_SHELF,
            LAW_LABEL,
            "P6-shelf-save",
            "P6-shelf-delete",
            "P6-shelf-list",
            "P6-shelf-show",
        ])?;
        Ok(())
    }
}

mod p7 {
    use super::*;

    const LAW_MUTATING_JOURNAL: &str = "P7-MUTATION-JOURNAL";
    const LAW_READ_ONLY: &str = "P7-READONLY-JOURNAL";
    const LAW_REPORT: &str = "P7-REPORT-ZIP";

    /// Returns executable laws for P7 journal, recovery, hooks, and reports.
    pub fn laws() -> Vec<Law> {
        vec![
            law(
                LAW_MUTATING_JOURNAL,
                "P7",
                "mutating commands record journal entries.",
                "src/core/journal.rs and src/cli/dispatch.rs",
                &[
                    "mutating fixture commands",
                    "journal files remain in .sd/journal",
                ],
            ),
            law(
                LAW_READ_ONLY,
                "P7",
                "journal, hooks status, and recovery scan do not mutate the worktree.",
                "src/ops/recovery.rs and src/guard/hooks.rs",
                &["read-only command replay", "no tracked worktree writes"],
            ),
            law(
                LAW_REPORT,
                "P7",
                "report create writes a readable diagnostic zip archive.",
                "src/maintenance/report.rs",
                &["generated temp archive", "manifest.json must be present"],
            ),
        ]
    }

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    pub struct P7State {
        mutating_count: u32,
        journaled_mutations: u32,
        read_only_writes: u32,
        report_created: bool,
        report_has_manifest: bool,
    }

    impl P7State {
        fn initial() -> Self {
            Self {
                mutating_count: 0,
                journaled_mutations: 0,
                read_only_writes: 0,
                report_created: false,
                report_has_manifest: false,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum P7Action {
        Mutate,
        Journal,
        HooksStatus,
        RecoveryScan,
        ReportCreate,
    }

    /// Supplies an independent bounded P7 journal and recovery state machine.
    pub struct P7Model {
        broken: bool,
    }

    impl StateMachine for P7Model {
        type State = P7State;
        type Action = P7Action;

        fn initial_states(&self) -> Vec<Self::State> {
            vec![P7State::initial()]
        }

        fn available_actions(&self, _state: &Self::State) -> Vec<Self::Action> {
            vec![
                P7Action::Mutate,
                P7Action::Journal,
                P7Action::HooksStatus,
                P7Action::RecoveryScan,
                P7Action::ReportCreate,
            ]
        }

        fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
            let mut next = state.clone();
            match action {
                P7Action::Mutate => {
                    next.mutating_count += 1;
                    next.journaled_mutations += 1;
                }
                P7Action::Journal | P7Action::HooksStatus | P7Action::RecoveryScan => {
                    next.read_only_writes += u32::from(self.broken);
                }
                P7Action::ReportCreate => {
                    next.report_created = true;
                    next.report_has_manifest = true;
                }
            }
            next
        }

        fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
            let mut violations = Vec::new();
            if state.mutating_count != state.journaled_mutations {
                violations.push(LawViolation {
                    law_id: LAW_MUTATING_JOURNAL.to_owned(),
                    detail: "mutation was not journaled".to_owned(),
                    step_index,
                });
            }
            if state.read_only_writes != 0 {
                violations.push(LawViolation {
                    law_id: LAW_READ_ONLY.to_owned(),
                    detail: "read-only command changed the worktree".to_owned(),
                    step_index,
                });
            }
            if state.report_created && !state.report_has_manifest {
                violations.push(LawViolation {
                    law_id: LAW_REPORT.to_owned(),
                    detail: "report omitted its manifest".to_owned(),
                    step_index,
                });
            }
            violations
        }
    }

    #[test]
    fn p7_spec_bfs_and_calibration() {
        let laws = laws();
        assert_eq!(laws.len(), 3);
        let valid = P7Model { broken: false };
        let report = explore_bfs(&valid, 96, 8).expect("P7 BFS must find no violation");
        assert!(report.visited_states > 0);

        let broken = P7Model { broken: true };
        assert_calibration_fails("p7-broken-readonly-calibration", LAW_READ_ONLY, || {
            explore_bfs(&broken, 96, 8)
                .map(|_| ())
                .map_err(|error| error.violation)
        });
    }

    #[derive(Clone, Debug)]
    struct P7Observed {
        code: i32,
        stdout: String,
        stderr: String,
        writes: Vec<WriteEvent>,
        action: P7Action,
    }

    struct P7OracleDriver<'a> {
        fixture: &'a OracleFixture,
        tracker: RefCell<ReachabilityTracker>,
    }

    impl OracleDriver for P7OracleDriver<'_> {
        type ModelState = P7State;
        type Action = P7Action;
        type Observed = P7Observed;

        fn reset(&mut self) {
            *self.tracker.get_mut() = ReachabilityTracker::new();
        }

        fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action) {
            let model = P7Model { broken: false };
            *model_state = model.step(model_state, action);
        }

        fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
            let before = snapshot_tree_digests(&self.fixture.root).expect("P7 pre-action snapshot");
            let (code, stdout, stderr) = match action {
                P7Action::Mutate => {
                    fs::write(self.fixture.root.join("tracked.txt"), b"p7-journal\n")
                        .expect("P7 mutating edit");
                    let result = self.fixture.raw(&["change", "p7-journal"]);
                    if result.0 == 0 {
                        self.fixture
                            .raw(&["assign", "-c", "p7-journal", "tracked.txt"])
                    } else {
                        result
                    }
                }
                P7Action::Journal => self.fixture.raw(&["journal"]),
                P7Action::HooksStatus => self.fixture.raw(&["hooks", "status"]),
                P7Action::RecoveryScan => self.fixture.raw(&["recovery", "scan"]),
                P7Action::ReportCreate => self.fixture.raw(&["report", "create"]),
            };
            let after = snapshot_tree_digests(&self.fixture.root).expect("P7 post-action snapshot");
            P7Observed {
                code,
                stdout,
                stderr,
                writes: diff_tree_digests(&before, &after),
                action: *action,
            }
        }

        fn check_step(
            &self,
            _model_state: &Self::ModelState,
            observed: &Self::Observed,
        ) -> Result<(), LawViolation> {
            use P7Action::*;

            let law_id = match observed.action {
                Mutate => LAW_MUTATING_JOURNAL,
                ReportCreate => LAW_REPORT,
                Journal | HooksStatus | RecoveryScan => LAW_READ_ONLY,
            };
            require(
                law_id,
                observed.code == 0,
                format_args!(
                    "{:?} failed: {}\n{}",
                    observed.action, observed.stdout, observed.stderr
                ),
            )?;
            let mut tracker = self.tracker.borrow_mut();
            match observed.action {
                Mutate => {
                    require(
                        law_id,
                        observed.writes.iter().any(|event| {
                            matches!(event, WriteEvent::Created(_) | WriteEvent::Modified(_))
                                && write_path(event).starts_with(".sd/journal")
                        }),
                        format_args!("mutation did not write the journal: {:?}", observed.writes),
                    )?;
                    tracker.record_law(LAW_MUTATING_JOURNAL);
                }
                Journal | HooksStatus | RecoveryScan => {
                    require_clean_worktree(law_id, &observed.writes)?;
                    tracker.record_law(LAW_READ_ONLY);
                }
                ReportCreate => {
                    require_clean_worktree(law_id, &observed.writes)?;
                    let envelope: Value = serde_json::from_str(&observed.stdout)
                        .map_err(|error| violation(law_id, error))?;
                    let data = &envelope["data"];
                    let path = data["file"]
                        .as_str()
                        .or_else(|| data["path"].as_str())
                        .ok_or_else(|| {
                            violation(law_id, format_args!("report path missing: {envelope}"))
                        })?;
                    let file = fs::File::open(path).map_err(|error| violation(law_id, error))?;
                    let mut archive =
                        ZipArchive::new(file).map_err(|error| violation(law_id, error))?;
                    archive
                        .by_name("manifest.json")
                        .map_err(|error| violation(law_id, error))?;
                    tracker.record_law(LAW_REPORT);
                }
            }
            Ok(())
        }
    }

    #[test]
    fn p7_oracle_write_trace() -> TestResult {
        let fixture = OracleFixture::new("p7")?;
        let mut driver = P7OracleDriver {
            fixture: &fixture,
            tracker: RefCell::default(),
        };
        let actions = vec![
            P7Action::Mutate,
            P7Action::Journal,
            P7Action::HooksStatus,
            P7Action::RecoveryScan,
            P7Action::ReportCreate,
        ];
        run_history(&mut driver, P7State::initial(), &actions)
            .map_err(|violation| format!("{violation:?}"))?;

        driver.tracker.borrow().assert_all_reached(&[
            LAW_MUTATING_JOURNAL,
            LAW_READ_ONLY,
            LAW_REPORT,
        ])?;
        Ok(())
    }

    #[test]
    fn p7_journal_read_only_without_interlock_repair() -> TestResult {
        let fixture = OracleFixture::new("p7-journal-ro")?;
        let meta = fixture.root.join(".sd").join("git-hooks-meta.json");
        fs::remove_file(&meta)?;
        let config_path = fixture.root.join(".git").join("config");
        let config_before = fs::read(&config_path)?;

        let (code, stdout, stderr) = fixture.raw(&["journal", "-m", "20"]);
        assert_eq!(
            code, 0,
            "journal failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        let envelope: Value = serde_json::from_str(&stdout)?;
        assert_eq!(envelope["ok"], true, "{envelope}");
        assert_eq!(
            fs::read(&config_path)?,
            config_before,
            "journal mutated .git/config"
        );
        Ok(())
    }

    /// A stopped undo leaves files in a mixed state, so the scan must name the command that ends it.
    #[test]
    fn p7_recovery_scan_reports_a_stopped_undo_until_it_finishes() -> TestResult {
        let fixture = OracleFixture::new("p7-stopped-undo")?;
        let sd = |args: &[&str], expected: i32| -> TestResult<Value> {
            let (code, stdout, stderr) = fixture.raw(args);
            assert_eq!(code, expected, "{args:?}: {stdout} {stderr}");
            Ok(serde_json::from_str(&stdout)?)
        };
        fs::write(fixture.root.join("tracked.txt"), "next\n")?;
        sd(&["submit", "-d", "next"], 0)?;
        let history: Value = serde_json::from_str(&fs::read_to_string(
            fixture.root.join(".sd/journal/undo/history.json"),
        )?)?;
        let event = history["undo"][0]["eventId"].as_str().ok_or("event")?;
        let lock = fixture.root.join(".git/index.lock");
        fs::write(&lock, b"")?;
        sd(&["undo", event], 1)?;
        fs::remove_file(&lock)?;

        let scan = sd(&["recovery", "scan"], 0)?;
        assert_eq!(scan["data"]["count"], 1, "{scan}");
        let entry = &scan["data"]["restores"][0];
        assert_eq!(entry["eventId"], event, "{scan}");
        assert_eq!(entry["recoveryCommand"], format!("sd undo {event}"));

        sd(&["undo", event], 0)?;
        let scan = sd(&["recovery", "scan"], 0)?;
        assert_eq!(scan["data"]["restores"], serde_json::json!([]), "{scan}");
        assert_eq!(scan["data"]["count"], 0, "{scan}");
        // Undo of a submit makes the submitted edit open work again.
        let opened = sd(&["opened"], 0)?;
        assert!(opened.to_string().contains("tracked.txt"), "{opened}");
        Ok(())
    }

    /// Other tools add Git worktrees that sd never set up. They use the hooks of the main worktree.
    #[test]
    fn p7_doctor_accepts_a_git_worktree_that_shares_the_managed_hooks() -> TestResult {
        let fixture = OracleFixture::new("p7-plain-worktree")?;
        fs::write(fixture.root.join("tracked.txt"), "one\n")?;
        let (code, stdout, _) = fixture.raw(&["submit", "-d", "one"]);
        assert_eq!(code, 0, "{stdout}");
        let interlock_ok = || -> TestResult<bool> {
            let (_, stdout, _) = fixture.raw(&["doctor"]);
            let doctor: Value = serde_json::from_str(&stdout)?;
            let records = doctor["data"].as_array().ok_or("doctor records")?;
            Ok(records.iter().all(|item| item["name"] != "git-interlock"))
        };
        assert!(interlock_ok()?);

        let repository = git2::Repository::open(&fixture.root)?;
        let linked = fixture.base.join("linked");
        repository.worktree("linked", &linked, None)?;
        assert!(!linked.join(".sd").exists());
        assert!(interlock_ok()?);

        // A worktree that sd set up and that lost its record is still a problem.
        fs::create_dir(linked.join(".sd"))?;
        assert!(!interlock_ok()?);
        fs::remove_dir(linked.join(".sd"))?;

        // The same applies when the main worktree lost the record.
        let record = fixture.root.join(".sd/git-hooks-meta.json");
        let bytes = fs::read(&record)?;
        fs::remove_file(&record)?;
        assert!(!interlock_ok()?);
        fs::write(&record, bytes)?;
        assert!(interlock_ok()?);
        Ok(())
    }

    /// One damaged entry must not hide the other recovery data, and its shelf must not be written.
    #[test]
    fn p7_recovery_scan_reports_damaged_set_aside_work() -> TestResult {
        let fixture = OracleFixture::new("p7-set-aside-damaged")?;
        let sd = |args: &[&str], expected: i32| -> TestResult<Value> {
            let (code, stdout, stderr) = fixture.raw(args);
            assert_eq!(code, expected, "{args:?}: {stdout} {stderr}");
            Ok(serde_json::from_str(&stdout)?)
        };
        let history = || -> TestResult<Value> {
            let path = fixture.root.join(".sd/journal/undo/history.json");
            Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
        };
        fs::write(fixture.root.join("tracked.txt"), "one\n")?;
        sd(&["submit", "-d", "one"], 0)?;
        let before = history()?;
        let event = before["undo"][0]["eventId"].as_str().ok_or("event")?;
        fs::write(fixture.root.join("tracked.txt"), "newer work\n")?;
        sd(&["undo", event], 0)?;
        sd(&["submit", "-d", "ends the redo step"], 0)?;
        let after = history()?;
        let saved = after["stashes"][0]["stash"]["file"]
            .as_str()
            .ok_or("saved file")?;
        let bytes = fs::read(saved)?;
        fs::write(saved, &bytes[..bytes.len() - 3])?;

        let scan = sd(&["recovery", "scan"], 0)?;
        let entry = &scan["data"]["setAside"][0];
        assert_eq!(entry["eventId"], event, "{scan}");
        assert!(entry["error"].is_string(), "{scan}");
        sd(&["recovery", "shelve", event], 1)?;
        let shelves = sd(&["shelf", "list"], 0)?;
        assert_eq!(shelves["data"], serde_json::json!([]), "{shelves}");
        assert_eq!(history()?["stashes"][0]["eventId"], event);

        fs::write(saved, bytes)?;
        let shelved = sd(&["recovery", "shelve", event], 0)?;
        assert_eq!(shelved["data"][0]["fileCount"], 1, "{shelved}");
        assert!(!Path::new(saved).exists());
        Ok(())
    }

    /// An export has no undo data, so an import must not change the format version of the repository.
    #[test]
    fn p7_recovery_import_keeps_the_format_version_of_the_repository() -> TestResult {
        let fixture = OracleFixture::new("p7-import-format")?;
        let sd = |args: &[&str]| -> TestResult {
            let (code, stdout, stderr) = fixture.raw(args);
            assert_eq!(code, 0, "{args:?}: {stdout} {stderr}");
            Ok(())
        };
        let exported = fixture.home.join("export.zip");
        sd(&["recovery", "export", "-o", &exported.to_string_lossy()])?;
        // An older sd wrote version 1.
        let old = fixture.home.join("old-export.zip");
        let mut source = zip::ZipArchive::new(fs::File::open(&exported)?)?;
        let mut target = zip::ZipWriter::new(fs::File::create(&old)?);
        let mut changed = 0;
        for index in 0..source.len() {
            let mut entry = source.by_index(index)?;
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            if entry.name() == "workspace/meta.json" {
                let mut metadata: Value = serde_json::from_slice(&bytes)?;
                metadata["version"] = 1.into();
                bytes = serde_json::to_vec(&metadata)?;
                changed += 1;
            }
            target.start_file(entry.name(), zip::write::SimpleFileOptions::default())?;
            target.write_all(&bytes)?;
        }
        target.finish()?;
        assert_eq!(changed, 1);
        sd(&["recovery", "import", "-i", &old.to_string_lossy()])?;
        sd(&["status"])?;
        let metadata: Value =
            serde_json::from_slice(&fs::read(fixture.root.join(".sd/meta.json"))?)?;
        assert_eq!(metadata["version"], 2);
        Ok(())
    }

    #[test]
    fn p7_journal_and_undo_defaults_match_measured_retention_caps() -> TestResult {
        let fixture = OracleFixture::new("p7-journal-retention-defaults")?;
        let (code, stdout, stderr) = fixture.raw(&["config"]);
        assert_eq!(
            code, 0,
            "config failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        let envelope: Value = serde_json::from_str(&stdout)?;
        let rows = envelope["data"]
            .as_array()
            .ok_or("config data array missing")?;
        let value_for = |key: &str| -> Option<&str> {
            rows.iter()
                .find(|row| row["key"].as_str() == Some(key))
                .and_then(|row| row["value"].as_str())
        };
        assert_eq!(value_for("journal.ringMaxBytes"), Some("16777216"));
        assert_eq!(value_for("journal.undo.maxEntries"), Some("25"));
        assert_eq!(value_for("journal.undo.maxBytes"), Some("134217728"));

        let stray = fixture
            .root
            .join(".sd")
            .join("journal")
            .join("unexpected-legacy.dpk");
        fs::create_dir_all(stray.parent().ok_or("missing journal dir")?)?;
        fs::write(&stray, b"stray")?;
        let (doc_code, doc_out, _) = fixture.raw(&["doctor"]);
        assert_eq!(
            doc_code, 1,
            "doctor must flag stray journal entry: {doc_out}"
        );
        assert!(
            doc_out.contains("journal-structure"),
            "expected journal-structure issue: {doc_out}"
        );
        let (fix_code, fix_out, fix_err) = fixture.raw(&["doctor", "fix"]);
        assert_eq!(
            fix_code, 0,
            "doctor fix failed\nstdout:\n{fix_out}\nstderr:\n{fix_err}"
        );
        assert!(
            !stray.exists(),
            "doctor fix must remove stray journal entry"
        );
        Ok(())
    }

    #[test]
    fn p7_interlock_uninit_preserves_legacy_v1_hooks_and_doctor_fix_migrates() -> TestResult {
        let fixture = OracleFixture::new("p7-interlock-v1-legacy")?;
        let sd_dir = fixture.root.join(".sd");
        let hooks_dir = sd_dir.join("git-hooks");
        fs::remove_dir_all(&hooks_dir)?;
        fs::create_dir_all(&hooks_dir)?;
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        for (name, verb, guidance) in [
            ("pre-commit", "commit", "sd submit"),
            ("reference-transaction", "commit", "sd submit"),
            ("pre-push", "push", "sd push"),
        ] {
            let body = [
                "#!/bin/sh",
                "",
                "hook_dir=$(CDPATH= cd -- \"$(dirname \"$0\")\" && pwd)",
                "hook_path=$0",
                "prior_hook_path=\"$hook_path.old\"",
                "guard_path=\"$hook_dir/.dispatching-$(basename \"$hook_path\")\"",
                "",
                "if [ -f \"$guard_path\" ]; then",
                "  echo 'soda: managed hook recursion detected' >&2",
                "  exit 1",
                "fi",
                "",
                "if [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
                "  if [ -f \"$prior_hook_path\" ]; then",
                "    : > \"$guard_path\"",
                "    \"$prior_hook_path\" \"$@\"",
                "    status=$?",
                "    rm -f \"$guard_path\"",
                "    exit \"$status\"",
                "  fi",
                "  exit 0",
                "fi",
                "",
                "if [ -f \"$hook_dir/.developer-disabled\" ] || [ -f \"$hook_dir/.disabled\" ]; then",
                "  exit 0",
                "fi",
                "",
                &format!("echo 'soda: raw git {verb} blocked in this sd-powered repo' >&2"),
                &format!("echo 'Use \"{guidance}\" instead.' >&2"),
                "exit 1",
                "",
            ]
            .join("\n");
            fs::write(hooks_dir.join(name), body)?;
        }
        {
            let repo = Repository::open(&fixture.root)?;
            repo.config()?.set_str(
                "core.hooksPath",
                &hooks_dir.to_string_lossy().replace('\\', "/"),
            )?;
        }

        let (uninit_code, uninit_out, _) = fixture.raw(&["uninit"]);
        assert_eq!(
            uninit_code, 1,
            "uninit must refuse missing provenance: {uninit_out}"
        );
        assert!(
            hooks_dir.join("pre-commit").is_file(),
            "uninit must preserve legacy hook scripts"
        );

        let (fix_code, fix_out, fix_err) = fixture.raw(&["doctor", "fix"]);
        assert_eq!(
            fix_code, 0,
            "doctor fix failed\nstdout:\n{fix_out}\nstderr:\n{fix_err}"
        );
        let (status_code, status_out, _) = fixture.raw(&["hooks", "status"]);
        assert_eq!(status_code, 0, "hooks status failed: {status_out}");
        let status_json: Value = serde_json::from_str(&status_out)?;
        assert_eq!(status_json["data"]["healthy"], true, "{status_json}");
        assert_eq!(status_json["data"]["protected"], true, "{status_json}");
        Ok(())
    }

    /// An included file has the same setting, so only a value at the end of the config is in effect.
    #[test]
    fn p7_doctor_fix_rebuilds_hooks_behind_an_included_setting() -> TestResult {
        let fixture = OracleFixture::new("p7-included-hooks")?;
        let user_hooks = fixture.base.join("user-hooks");
        fs::create_dir_all(&user_hooks)?;
        let included = fixture.root.join(".git/hooks.inc");
        let user_text = user_hooks.to_string_lossy().replace('\\', "/");
        let included_text = format!("[core]\n\thooksPath = {user_text}\n");
        fs::write(&included, &included_text)?;
        fs::remove_file(fixture.root.join(".sd/git-hooks-meta.json"))?;
        fs::remove_dir_all(fixture.root.join(".sd/git-hooks"))?;
        let config = fixture.root.join(".git/config");
        git2::Config::open(&config)?.remove("core.hooksPath")?;
        let text = fs::read_to_string(&config)?;
        fs::write(&config, format!("{text}\n[include]\n\tpath = hooks.inc\n"))?;

        let (code, stdout, stderr) = fixture.raw(&["doctor", "fix"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let effective = Repository::open(&fixture.root)?
            .config()?
            .get_string("core.hooksPath")?;
        assert!(Path::new(&effective).join("pre-commit").is_file());
        assert_eq!(
            fs::read_to_string(Path::new(&effective).join("prior.path"))?.trim(),
            user_text,
            "the hooks of the user must stay active"
        );
        assert_eq!(fs::read_to_string(&included)?, included_text);
        assert!(!fixture.root.join(".git/config.lock").exists());
        Ok(())
    }

    #[test]
    fn p7_interlock_empty_managed_hooks_recovered_by_doctor_fix() -> TestResult {
        let fixture = OracleFixture::new("p7-interlock-empty-hooks")?;
        let sd_dir = fixture.root.join(".sd");
        let hooks_dir = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_dir)?;
        fs::create_dir_all(&hooks_dir)?;
        fs::write(hooks_dir.join(".lock"), b"")?;
        {
            let repo = Repository::open(&fixture.root)?;
            repo.config()?.set_str(
                "core.hooksPath",
                &hooks_dir.to_string_lossy().replace('\\', "/"),
            )?;
        }
        let (fix_code, fix_out, fix_err) = fixture.raw(&["doctor", "fix"]);
        assert_eq!(
            fix_code, 0,
            "doctor fix empty hooks failed\nstdout:\n{fix_out}\nstderr:\n{fix_err}"
        );
        let (status_code, status_out, _) = fixture.raw(&["hooks", "status"]);
        assert_eq!(status_code, 0, "hooks status failed: {status_out}");
        let status_json: Value = serde_json::from_str(&status_out)?;
        assert_eq!(status_json["data"]["healthy"], true, "{status_json}");
        Ok(())
    }
}

mod p8 {
    use super::*;

    const LAW_SCHEMA_HELP: &str = "P8-SCHEMA-HELP-READONLY";
    const LAW_CONFIG: &str = "P8-CONFIG-SINGLE-OWNER";
    const LAW_INVALID_FLAG: &str = "P8-LONG-FLAG-REJECT";
    const CONFIG_PATH: &str = ".sd/config.json";

    /// Returns executable laws for P8 schema, config, help, and diagnostics.
    pub fn laws() -> Vec<Law> {
        vec![
            law(
                LAW_SCHEMA_HELP,
                "P8",
                "schema and help are pure read-only commands with valid JSON/text.",
                "src/core/schema.rs and src/core/help.rs",
                &[
                    "no tracked repository writes",
                    "schema is JSON and help is text",
                ],
            ),
            law(
                LAW_CONFIG,
                "P8",
                "config set persists through the single config owner and config get reads it back.",
                "src/core/config/mod.rs",
                &["isolated profile home", "exact string value round trip"],
            ),
            law(
                LAW_INVALID_FLAG,
                "P8",
                "unknown long flags such as --foo are rejected with exit 1.",
                "src/cli/dispatch.rs",
                &["invalid flag command", "no repository mutation"],
            ),
        ]
    }

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    pub struct P8State {
        schema_read: bool,
        help_read: bool,
        config_set: bool,
        config_value: Option<&'static str>,
        dev_status: bool,
        invalid_exit: Option<i32>,
    }

    impl P8State {
        fn initial() -> Self {
            Self {
                schema_read: false,
                help_read: false,
                config_set: false,
                config_value: None,
                dev_status: false,
                invalid_exit: None,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum P8Action {
        Schema,
        Help,
        ConfigSet,
        ConfigGet,
        DevStatus,
        InvalidFlag,
    }

    /// Supplies an independent bounded P8 meta-command state machine.
    pub struct P8Model {
        broken: bool,
    }

    impl StateMachine for P8Model {
        type State = P8State;
        type Action = P8Action;

        fn initial_states(&self) -> Vec<Self::State> {
            vec![P8State::initial()]
        }

        fn available_actions(&self, _state: &Self::State) -> Vec<Self::Action> {
            vec![
                P8Action::Schema,
                P8Action::Help,
                P8Action::ConfigSet,
                P8Action::ConfigGet,
                P8Action::DevStatus,
                P8Action::InvalidFlag,
            ]
        }

        fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
            let mut next = state.clone();
            match action {
                P8Action::Schema => next.schema_read = true,
                P8Action::Help => next.help_read = true,
                P8Action::ConfigSet => {
                    next.config_set = true;
                    next.config_value = Some(if self.broken { "wrong" } else { "false" });
                }
                P8Action::ConfigGet => {}
                P8Action::DevStatus => next.dev_status = true,
                P8Action::InvalidFlag => next.invalid_exit = Some(1),
            }
            next
        }

        fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
            let mut violations = Vec::new();
            if state.config_set && state.config_value != Some("false") {
                violations.push(LawViolation {
                    law_id: LAW_CONFIG.to_owned(),
                    detail: "configuration persisted the wrong value".to_owned(),
                    step_index,
                });
            }
            if state.invalid_exit.is_some_and(|code| code != 1) {
                violations.push(LawViolation {
                    law_id: LAW_INVALID_FLAG.to_owned(),
                    detail: "invalid long flag was not rejected with exit 1".to_owned(),
                    step_index,
                });
            }
            violations
        }
    }

    /// The global switches work in any order before the command.
    #[test]
    fn p8_global_switches_work_in_any_order() -> TestResult {
        let fixture = OracleFixture::new("p8-switch-order")?;
        for prefix in [
            &["-z", "-g", "user.name=first"][..],
            &["-g", "user.name=first", "-z"][..],
            &["-z", "-g", "user.name=first", "-g", "user.name=second"][..],
        ] {
            let args = [prefix, &["status"][..]].concat();
            let (code, stdout, stderr) = fixture.raw(&args);
            assert_eq!(code, 0, "{args:?}: {stdout} {stderr}");
            let output: Value = serde_json::from_str(&stdout)?;
            assert_eq!(output["command"], "status", "{args:?}");
            assert!(output["performance"].is_object(), "{args:?}");
        }
        // The value after -g is a value even when it looks like the capture flag.
        let (code, stdout, _) = fixture.raw(&["-g", "-z", "status"]);
        assert_ne!(code, 0);
        let output: Value = serde_json::from_str(&stdout)?;
        assert!(output["performance"].is_null(), "{output}");
        Ok(())
    }

    #[test]
    fn p8_spec_bfs_and_calibration() {
        let laws = laws();
        assert_eq!(laws.len(), 3);
        let valid = P8Model { broken: false };
        let report = explore_bfs(&valid, 96, 8).expect("P8 BFS must find no violation");
        assert!(report.visited_states > 0);

        let broken = P8Model { broken: true };
        assert_calibration_fails("p8-broken-config-calibration", LAW_CONFIG, || {
            explore_bfs(&broken, 96, 8)
                .map(|_| ())
                .map_err(|error| error.violation)
        });
    }

    #[derive(Clone, Debug)]
    struct P8Observed {
        code: i32,
        stdout: String,
        stderr: String,
        writes: Vec<WriteEvent>,
        action: P8Action,
    }

    struct P8OracleDriver<'a> {
        fixture: &'a OracleFixture,
        tracker: RefCell<ReachabilityTracker>,
    }

    impl OracleDriver for P8OracleDriver<'_> {
        type ModelState = P8State;
        type Action = P8Action;
        type Observed = P8Observed;

        fn reset(&mut self) {
            *self.tracker.get_mut() = ReachabilityTracker::new();
        }

        fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action) {
            let model = P8Model { broken: false };
            *model_state = model.step(model_state, action);
        }

        fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
            let before = snapshot_tree_digests(&self.fixture.root).expect("P8 pre-action snapshot");
            let (code, stdout, stderr) = match action {
                P8Action::Schema => self.fixture.raw(&["schema"]),
                P8Action::Help => self.fixture.raw(&["help"]),
                P8Action::ConfigSet => {
                    self.fixture
                        .raw(&["config", "set", "sidequest.enabled", "false"])
                }
                P8Action::ConfigGet => self.fixture.raw(&["config", "get", "sidequest.enabled"]),
                P8Action::DevStatus => self.fixture.raw(&["dev", "git-interlock", "status"]),
                P8Action::InvalidFlag => self.fixture.raw(&["status", "--foo"]),
            };
            let after = snapshot_tree_digests(&self.fixture.root).expect("P8 post-action snapshot");
            P8Observed {
                code,
                stdout,
                stderr,
                writes: diff_tree_digests(&before, &after),
                action: *action,
            }
        }

        fn check_step(
            &self,
            model_state: &Self::ModelState,
            observed: &Self::Observed,
        ) -> Result<(), LawViolation> {
            use P8Action::*;

            let (law_id, expected_exit) = match observed.action {
                InvalidFlag => (
                    LAW_INVALID_FLAG,
                    model_state.invalid_exit.expect("invalid flag exit"),
                ),
                ConfigSet | ConfigGet => (LAW_CONFIG, 0),
                Schema | Help | DevStatus => (LAW_SCHEMA_HELP, 0),
            };
            require(
                law_id,
                observed.code == expected_exit,
                format_args!(
                    "{:?} returned {}: {}\n{}",
                    observed.action, observed.code, observed.stdout, observed.stderr
                ),
            )?;
            require_clean_worktree(law_id, &observed.writes)?;
            let mut tracker = self.tracker.borrow_mut();
            match observed.action {
                InvalidFlag => {
                    require(
                        law_id,
                        observed.writes.is_empty(),
                        format_args!("invalid flag wrote files: {:?}", observed.writes),
                    )?;
                    require(
                        law_id,
                        observed.stdout.contains("--foo") || observed.stderr.contains("--foo"),
                        "invalid flag diagnostic did not identify --foo",
                    )?;
                    require(
                        law_id,
                        observed.stdout.contains("Usage: sd status [-s]."),
                        format_args!(
                            "invalid flag diagnostic did not include schema usage: {}",
                            observed.stdout
                        ),
                    )?;
                    tracker.record_law(LAW_INVALID_FLAG);
                }
                Schema => {
                    let schema: Value = serde_json::from_str(&observed.stdout)
                        .map_err(|error| violation(law_id, error))?;
                    require(
                        law_id,
                        schema["commands"]
                            .as_array()
                            .is_some_and(|commands| !commands.is_empty()),
                        "schema output lacks a command catalog",
                    )?;
                    tracker.record_law(LAW_SCHEMA_HELP);
                }
                Help => {
                    require(
                        law_id,
                        observed.stdout.is_empty() && !observed.stderr.trim().is_empty(),
                        "help must emit plain text to stderr, not stdout",
                    )?;
                    tracker.record_branch("P8-help-text");
                }
                ConfigSet => {
                    require(
                        law_id,
                        observed.writes.iter().any(|event| {
                            matches!(event, WriteEvent::Created(_) | WriteEvent::Modified(_))
                                && write_path(event) == Path::new(CONFIG_PATH)
                        }),
                        format_args!(
                            "config set did not write {CONFIG_PATH}: {:?}",
                            observed.writes
                        ),
                    )?;
                    let bytes = fs::read(self.fixture.root.join(CONFIG_PATH))
                        .map_err(|error| violation(law_id, error))?;
                    let config: Value =
                        serde_json::from_slice(&bytes).map_err(|error| violation(law_id, error))?;
                    require(
                        law_id,
                        config["sidequest"]["enabled"].as_str() == model_state.config_value,
                        format_args!("workspace config has the wrong value: {config}"),
                    )?;
                    tracker.record_branch("P8-config-set");
                }
                ConfigGet => {
                    let output: Value = serde_json::from_str(&observed.stdout)
                        .map_err(|error| violation(law_id, error))?;
                    let expected = model_state
                        .config_value
                        .ok_or_else(|| violation(law_id, "missing expected config value"))?;
                    require(
                        law_id,
                        output["data"][0]["value"].as_str() == Some(expected),
                        format_args!("config get returned the wrong value: {output}"),
                    )?;
                    tracker.record_law(LAW_CONFIG);
                }
                DevStatus => {}
            }
            Ok(())
        }
    }

    #[test]
    fn p8_oracle_write_trace() -> TestResult {
        let fixture = OracleFixture::new("p8")?;
        let mut driver = P8OracleDriver {
            fixture: &fixture,
            tracker: RefCell::default(),
        };
        let actions = vec![
            P8Action::Schema,
            P8Action::Help,
            P8Action::ConfigSet,
            P8Action::ConfigGet,
            P8Action::DevStatus,
            P8Action::InvalidFlag,
        ];
        run_history(&mut driver, P8State::initial(), &actions)
            .map_err(|violation| format!("{violation:?}"))?;

        driver.tracker.borrow().assert_all_reached(&[
            LAW_SCHEMA_HELP,
            LAW_CONFIG,
            LAW_INVALID_FLAG,
            "P8-help-text",
            "P8-config-set",
        ])?;
        let (help_code, help_out, help_err) = fixture.raw(&["help"]);
        assert_eq!(help_code, 0, "sd help failed: {help_err}");
        let help_text = format!("{help_out}{help_err}");
        assert!(help_text.contains("dir/...") && help_text.contains("dir/*"));
        assert!(help_text.contains("submit [options] [files...]"));
        assert!(help_text.contains("history [options] [paths...]"));
        Ok(())
    }

    /// `-z` returns the report in the result, and sticky capture writes a file instead.
    #[test]
    fn p8_performance_capture_returns_the_report_in_the_result() -> TestResult {
        let fixture = OracleFixture::new("p8-perf")?;
        let perf_dir = fixture.root.join(".sd").join("perf");
        let report_count = || fs::read_dir(&perf_dir).map_or(0, |entries| entries.count());
        let captured = |args: &[&str]| -> TestResult<Value> {
            let before = report_count();
            let (code, stdout, stderr) = fixture.raw(args);
            assert_eq!(code, 0, "{args:?}\n{stdout}\n{stderr}");
            let envelope: Value = serde_json::from_str(&stdout)?;
            assert_eq!(envelope["ok"], true, "{envelope}");
            assert!(envelope.get("data").is_some(), "{envelope}");
            assert_eq!(report_count(), before, "{args:?} must not write a file");
            assert!(!stderr.contains("perf"), "{args:?}\n{stderr}");
            let report = envelope["performance"].clone();
            assert_eq!(report["schemaVersion"], 1, "{report}");
            assert_eq!(report["exitCode"], 0, "{report}");
            Ok(report)
        };
        let has_phase = |report: &Value, name: &str| {
            report["phases"].as_array().is_some_and(|phases| {
                phases
                    .iter()
                    .any(|phase| phase["name"] == name && phase["durationMs"].is_number())
            })
        };

        for args in [["-z", "status"], ["status", "-z"], ["status", "-Z"]] {
            let report = captured(&args)?;
            assert_eq!(report["command"], "status", "{report}");
            assert!(has_phase(&report, "runtime:build-context"), "{report}");
            assert!(has_phase(&report, "runtime:command"), "{report}");

            // The executable reads the global switches before it calls the library.
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_sd"))
                .arg("-g")
                .arg(format!("profile.home={}", fixture.home.display()))
                .args(args)
                .current_dir(&fixture.root)
                .output()?;
            let envelope: Value = serde_json::from_slice(&output.stdout)?;
            assert_eq!(envelope["ok"], true, "{envelope}");
            assert_eq!(
                envelope["performance"]["command"], "status",
                "{args:?}: {envelope}"
            );
        }

        fs::write(fixture.root.join("tracked.txt"), b"changed\n")?;
        let report = captured(&["submit", "-d", "perf capture", "-z"])?;
        for phase in [
            "submit:reconcile",
            "submit:undo-before",
            "submit:commit",
            "git:write-pack",
            "submit:undo-after",
        ] {
            assert!(has_phase(&report, phase), "missing {phase}: {report}");
        }
        assert!(
            report["events"].as_array().is_some_and(|events| events
                .iter()
                .any(|event| event["name"] == "submit:files" && event["value"] == 1)),
            "{report}"
        );

        let (code, stdout, stderr) = fixture.raw(&["diff", "missing.txt", "-z"]);
        assert_ne!(code, 0);
        let failed: Value = serde_json::from_str(&stdout)?;
        assert_eq!(failed["ok"], false, "{stderr}");
        assert_eq!(failed["performance"]["exitCode"], code, "{failed}");

        // Help is text, so the JSON result holds the text beside the report. No file is written.
        let before = report_count();
        for (args, text) in [
            (&["status", "-h", "-z"][..], "Usage: sd status"),
            (&["-z", "help", "status"], "sd status"),
            (&["help", "-z"], "sd help"),
        ] {
            let (code, stdout, stderr) = fixture.raw(args);
            assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
            assert_eq!(stderr, "", "{args:?}");
            let envelope: Value = serde_json::from_str(&stdout)?;
            assert_eq!(envelope["ok"], true, "{envelope}");
            assert!(
                envelope["data"]["text"]
                    .as_str()
                    .is_some_and(|help| help.contains(text)),
                "{args:?}: {envelope}"
            );
            assert_eq!(envelope["performance"]["exitCode"], 0, "{envelope}");
        }
        for args in [
            &["help", "missing", "-z"][..],
            &["status", "--long", "-z"],
            &["-z", "status", "--long"],
        ] {
            let (code, stdout, stderr) = fixture.raw(args);
            assert_ne!(code, 0, "{args:?}");
            let envelope: Value = serde_json::from_str(&stdout)
                .map_err(|error| format!("{args:?}: {error}: {stdout}{stderr}"))?;
            assert_eq!(envelope["ok"], false, "{envelope}");
            assert!(envelope["error"].is_string(), "{envelope}");
            assert_eq!(envelope["performance"]["exitCode"], code, "{envelope}");
        }
        assert_eq!(report_count(), before);

        assert_eq!(fixture.raw(&["dev", "perf", "on"]).0, 0);
        for (args, returned) in [(&["status"][..], false), (&["status", "-z"], true)] {
            let before = report_count();
            let (_, stdout, stderr) = fixture.raw(args);
            assert_eq!(report_count(), before + 1, "{args:?}\n{stderr}");
            let envelope: Value = serde_json::from_str(&stdout)?;
            assert_eq!(
                envelope.get("performance").is_some(),
                returned,
                "{envelope}"
            );
            let path = Path::new(stderr.lines().last().ok_or("report path")?);
            let report: Value = serde_json::from_slice(&fs::read(path)?)?;
            assert_eq!(report["command"], "status", "{report}");
        }
        assert_eq!(fixture.raw(&["dev", "perf", "off"]).0, 0);
        let before = report_count();
        assert_eq!(fixture.raw(&["status"]).0, 0);
        assert_eq!(report_count(), before);
        Ok(())
    }

    /// Each command family must name its slow step, so a report explains where the time went.
    #[test]
    fn p8_performance_capture_names_the_slow_step_of_each_command_family() -> TestResult {
        let fixture = OracleFixture::new("p8-perf-families")?;
        // The in-process CLI resolves a relative output path against the test process directory.
        let archive = fixture
            .root
            .join(".sd")
            .join("out.dpk")
            .to_string_lossy()
            .into_owned();
        fs::write(fixture.root.join("tracked.txt"), b"changed\n")?;
        for (args, expected) in [
            (&["status"][..], "git:status"),
            (&["status"], "status:scan-worktree"),
            (&["status"], "runtime:check-format"),
            (&["opened"], "git:status"),
            (&["opened"], "git:read-head"),
            (&["opened"], "opened:match-changelists"),
            (&["opened"], "opened:classify-files"),
            (&["opened"], "git:close"),
            (&["diff"], "git:diff-worktree"),
            (&["diff"], "diff:read-files"),
            (&["tdiff"], "review:render"),
            (&["history"], "git:walk-history"),
            (&["annotate", "tracked.txt"], "git:blame"),
            (&["files", "..."], "git:list-tree"),
            (&["config", "list"], "config:run"),
            (&["journal"], "journal:read"),
            (&["recovery"], "recovery:scan"),
            (&["doctor"], "doctor:git-index"),
            (&["hooks", "status"], "hook:inspect-interlock"),
            (&["sidequest", "list"], "sidequest:load-registry"),
            (&["pack", "-o", &archive], "archive:write"),
            (
                &["assign", "-c", "work", "tracked.txt"],
                "assign:match-files",
            ),
            (&["shelf", "save", "work"], "shelf:verify"),
            (&["shelf", "restore"], "shelf:restore-files"),
            (&["revert", "-a"], "revert:write-files"),
            (&["describe", "HEAD"], "git:compare-trees"),
            (&["doctor"], "undo:check-snapshot"),
            (&["stream", "create", "topic"], "stream:checkout"),
            (&["uninit"], "file:remove-tree"),
        ] {
            let mut captured = args.to_vec();
            captured.push("-z");
            let (_, stdout, stderr) = fixture.raw(&captured);
            let report = serde_json::from_str::<Value>(&stdout)
                .map_err(|error| format!("{args:?}: {error}\n{stdout}\n{stderr}"))?["performance"]
                .clone();
            let phases = report["phases"].as_array().ok_or("phases")?;
            assert!(
                phases.iter().any(|phase| phase["name"] == expected),
                "{args:?} is missing {expected}: {report}"
            );
            assert!(
                phases.iter().all(|phase| phase["selfMs"].is_number()
                    && phase["maxMs"].is_number() == (phase["count"] != 1)),
                "{args:?}: {report}"
            );
            if args == ["status"] {
                // The fixture has files only in the top folder, so one folder is read.
                let events = report["events"].as_array().ok_or("events")?;
                assert!(
                    events
                        .iter()
                        .any(|event| event["name"] == "git:folders-read" && event["value"] == 1),
                    "{report}"
                );
            }
            if args == ["uninit"] {
                // Capture must not restore the directory that the command removed.
                assert!(!fixture.root.join(".sd").exists());
            }
        }
        Ok(())
    }

    /// Worker threads read the file types, so each type must stay with its own file.
    #[test]
    fn p8_opened_gives_each_of_many_files_its_own_type() -> TestResult {
        let fixture = OracleFixture::new("p8-opened-types")?;
        let mut expected = std::collections::BTreeMap::new();
        for index in 0..40 {
            let path = format!("file{index:02}.dat");
            let (bytes, file_type) = if index % 3 == 0 {
                (&b"a\0b"[..], "binary")
            } else {
                (&b"text\n"[..], "text")
            };
            fs::write(fixture.root.join(&path), bytes)?;
            expected.insert(path, ("add".to_owned(), file_type.to_owned()));
        }
        let (code, stdout, stderr) =
            fixture.raw(&["assign", "-c", "work", "file00.dat", "file01.dat"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        fs::remove_file(fixture.root.join("tracked.txt"))?;

        let (code, stdout, stderr) = fixture.raw(&["opened"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let envelope: Value = serde_json::from_str(&stdout)?;
        let mut actual = std::collections::BTreeMap::new();
        let mut deleted = 0;
        for changelist in envelope["data"]["changelists"]
            .as_array()
            .ok_or("changelists")?
        {
            for file in changelist["files"].as_array().ok_or("files")? {
                let text = |key: &str| file[key].as_str().unwrap_or_default().to_owned();
                if text("action") == "delete" {
                    assert_eq!(text("path"), "tracked.txt", "{file}");
                    deleted += 1;
                } else {
                    actual.insert(text("path"), (text("action"), text("type")));
                }
            }
        }
        assert_eq!(actual, expected);
        assert_eq!(deleted, 1, "{envelope}");
        Ok(())
    }

    /// `-z` means performance capture on every command, and `-w` selects sparse paths.
    #[test]
    fn p8_capture_flag_has_one_meaning_and_sidequest_sparse_paths_use_w() -> TestResult {
        let catalog: Value = serde_json::from_str(include_str!("../../src/schema_catalog.json"))?;
        for command in catalog["commands"].as_array().ok_or("commands")? {
            for flag in command["input"]["flags"].as_array().into_iter().flatten() {
                assert_ne!(flag["name"], "-z", "{} redefines -z", command["path"]);
            }
        }

        let fixture = OracleFixture::new("p8-sparse-flag")?;
        for path in ["src/kept.txt", "docs/kept.txt", "other/skipped.txt"] {
            let path = fixture.root.join(path);
            fs::create_dir_all(path.parent().ok_or("parent")?)?;
            fs::write(path, b"text\n")?;
        }
        let (code, stdout, stderr) = fixture.raw(&["submit", "-d", "folders"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let children = fixture
            .base
            .join("sidequests")
            .to_string_lossy()
            .into_owned();

        // The old form must stop before it creates a full checkout, and it must name the new flag.
        let (code, stdout, _) = fixture.raw(&[
            "sidequest",
            "start",
            "old",
            "-l",
            &children,
            "-s",
            "off",
            "-z",
            "src",
        ]);
        assert_ne!(code, 0, "{stdout}");
        assert!(stdout.contains("-w <path>"), "{stdout}");
        assert!(!Path::new(&children).join("old").exists());

        let (code, stdout, stderr) = fixture.raw(&[
            "sidequest",
            "start",
            "sparse",
            "-l",
            &children,
            "-s",
            "off",
            "-w",
            "src",
            "-w",
            "docs",
            "-z",
        ]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let envelope: Value = serde_json::from_str(&stdout)?;
        assert_eq!(
            envelope["performance"]["command"], "sidequest",
            "{envelope}"
        );
        let child = Path::new(&children).join("sparse");
        assert!(child.join("src/kept.txt").is_file());
        assert!(child.join("docs/kept.txt").is_file());
        assert!(!child.join("other").exists());
        Ok(())
    }

    /// A switch that lost its letter must stop the command and name the new switch.
    #[test]
    fn p8_retired_switches_stop_and_name_the_new_switch() -> TestResult {
        let fixture = OracleFixture::new("p8-retired-switches")?;
        for (args, old, new) in [
            (&["chunk", "-d", "tracked.txt:1-1"][..], "-d", "-u"),
            (&["clone", "-d", "1", "missing", "copy"], "-d", "-m"),
            (&["config", "get", "user.name", "-g"], "-g", "-s"),
            (&["conflicts", "-c"], "-c", "-l"),
            (&["history", "-u", "-n"], "-n", "-x"),
            (&["journal", "-c", "submit"], "-c", "-v"),
            (
                &["resolve", "tracked.txt", "-c", "id", "-r", "mine"],
                "-c",
                "-l",
            ),
            (&["sidequest", "start", "child", "-m", "a=b"], "-m", "-p"),
            (&["assign", "-f", "list"], "-f", "-T"),
            (&["assign", "-o", "tracked.txt"], "-o", "-x"),
            (&["diff", "-i", "HEAD"], "-i", "-r"),
            (&["files", "-s", "-f", "list"], "-f", "-T"),
            (&["history", "-a"], "-a", "-t"),
            (&["history", "-f", "list"], "-f", "-T"),
            (&["history", "-o"], "-o", "-u"),
            (&["materialize", "tracked.txt", "-r", "1"], "-r", "-s"),
            (&["pull", "-r", "origin"], "-r", "-R"),
            (&["push", "-r", "origin"], "-r", "-R"),
            (&["remove", "-k", "tracked.txt"], "-k", "-u"),
            (&["resolve", "tracked.txt", "-a", "main"], "-a", "-r"),
            (&["resolve", "tracked.txt", "-b"], "-b", "-r base"),
            (&["shelf", "restore", "-k"], "-k", "-p"),
            (&["sidequest", "list", "-o", "me"], "-o", "-O"),
            (&["sidequest", "start", "child", "-r", "dir"], "-r", "-l"),
            (&["stream", "compact", "-b", "HEAD"], "-b", "-r"),
            (&["submit", "-f", "list"], "-f", "-T"),
            (&["submit", "-o"], "-o", "-x"),
            (&["sync", "-r", "origin"], "-r", "-R"),
            (&["vdiff", "-r"], "-r", "-t"),
        ] {
            let (code, stdout, _) = fixture.raw(args);
            assert_ne!(code, 0, "{args:?}\n{stdout}");
            let expected = format!("{old} is now {new}. Use {new}.");
            assert!(stdout.contains(&expected), "{args:?}\n{stdout}");
        }
        // The value of another switch and a path after `--` are not switches.
        for args in [
            &["journal", "-v", "-c"][..],
            &["history", "-u", "-r", "none", "--", "-n"],
        ] {
            let (_, stdout, _) = fixture.raw(args);
            assert!(!stdout.contains("is now"), "{args:?}\n{stdout}");
        }

        let children = fixture
            .base
            .join("sidequests")
            .to_string_lossy()
            .into_owned();
        let (code, stdout, stderr) = fixture.raw(&[
            "sidequest",
            "start",
            "child",
            "-l",
            &children,
            "-s",
            "off",
            "-p",
            "run.host=test",
        ]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let (code, stdout, stderr) = fixture.raw(&["sidequest", "list"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let envelope: Value = serde_json::from_str(&stdout)?;
        assert_eq!(
            envelope["data"][0]["metadata"]["run.host"], "test",
            "{envelope}"
        );
        Ok(())
    }

    /// These two fields show which sidequests need a refresh and which ones nobody continued.
    #[test]
    fn p8_sidequest_list_reports_origin_drift_and_last_activity() -> TestResult {
        let fixture = OracleFixture::new("p8-list-activity")?;
        let children = fixture.base.join("children");
        let run = |cwd: &Path, args: &[&str]| -> TestResult<Value> {
            let (code, stdout, stderr) =
                crate::support::native_cli::run_in_process_cli(cwd, &fixture.home, args);
            assert_eq!(code, 0, "{args:?}: {stdout}\n{stderr}");
            Ok(serde_json::from_str::<Value>(&stdout)?["data"].clone())
        };
        let submit = |cwd: &Path, text: &str| -> TestResult {
            fs::write(cwd.join("tracked.txt"), text)?;
            run(cwd, &["submit", "-d", text])?;
            Ok(())
        };
        let fields = || -> TestResult<(Value, Value)> {
            let record = run(&fixture.root, &["sidequest", "list"])?[0].clone();
            Ok((
                record["originAhead"].clone(),
                record["lastActivity"].clone(),
            ))
        };
        let children = children.to_str().ok_or("children")?;
        run(&fixture.root, &["init"])?;
        let started = run(
            &fixture.root,
            &["sidequest", "start", "child", "-l", children, "-s", "off"],
        )?;
        let child = Path::new(started[0]["path"].as_str().ok_or("path")?).to_path_buf();
        assert_eq!(started[0]["integrationMode"], "rebase");
        assert_eq!(started[0]["finishMode"], "squash");
        let status = run(
            &fixture.root,
            &[
                "-g",
                "sidequest.integrationMode=merge",
                "-g",
                "sidequest.finishMode=preserve",
                "sidequest",
                "status",
                "child",
            ],
        )?;
        assert_eq!(status[0]["integrationMode"], started[0]["integrationMode"]);
        assert_eq!(status[0]["finishMode"], "squash");
        assert_eq!(fields()?.0, 0);

        submit(&fixture.root, "origin one\n")?;
        submit(&fixture.root, "origin two\n")?;
        submit(&child, "child\n")?;
        let (ahead, activity) = fields()?;
        assert_eq!(ahead, 2);
        // The last commit of the sidequest changed this line, so both commands show its time.
        let lines = run(&child, &["annotate", "tracked.txt"])?;
        assert!(activity.is_string(), "{activity}");
        assert_eq!(activity, lines[0]["date"]);

        // A lost ref must not stop the list.
        git2::Repository::open(&fixture.root)?
            .find_reference("refs/sd/streams/child")?
            .delete()?;
        assert_eq!(fields()?, (2.into(), Value::Null));
        Ok(())
    }

    /// The registry holds the sidequests of every repository. Only `-a` shows them all.
    #[test]
    fn p8_sidequest_list_all_shows_each_repository_from_any_directory() -> TestResult {
        let first = OracleFixture::new("p8-list-all-first")?;
        let second = OracleFixture::new("p8-list-all-second")?;
        let outside = first.base.join("outside");
        fs::create_dir_all(&outside)?;
        let children = first.base.join("children");
        let children = children.to_str().ok_or("children")?;
        let run = |cwd: &Path, args: &[&str]| -> TestResult<Value> {
            let (code, stdout, stderr) =
                crate::support::native_cli::run_in_process_cli(cwd, &first.home, args);
            assert_eq!(code, 0, "{args:?}: {stdout}\n{stderr}");
            Ok(serde_json::from_str::<Value>(&stdout)?["data"].clone())
        };
        for (fixture, name, owner) in [(&first, "one", "alice"), (&second, "two", "bob")] {
            run(&fixture.root, &["init"])?;
            run(
                &fixture.root,
                &[
                    "sidequest",
                    "start",
                    name,
                    "-l",
                    children,
                    "-s",
                    "off",
                    "-O",
                    owner,
                ],
            )?;
        }
        let list = |cwd: &Path, switches: &[&str]| -> TestResult<Vec<(String, String)>> {
            let data = run(cwd, &[&["sidequest", "list"], switches].concat())?;
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            let records = data.as_array().ok_or("records")?;
            for record in records {
                let root = Path::new(record["repoRoot"].as_str().ok_or("repoRoot")?);
                let owner = if record["name"] == "one" {
                    &first
                } else {
                    &second
                };
                assert_eq!(root.canonicalize()?, owner.root.canonicalize()?);
            }
            Ok(records
                .iter()
                .map(|record| (text(&record["name"]), text(&record["scope"])))
                .collect())
        };
        let entry = |name: &str, scope: &str| (name.to_owned(), scope.to_owned());

        assert_eq!(list(&first.root, &[])?, [entry("one", "repo-local")]);
        assert_eq!(
            list(&first.root, &["-a"])?,
            [entry("one", "repo-local"), entry("two", "global")]
        );
        assert!(list(&outside, &[])?.is_empty());
        assert_eq!(
            list(&outside, &["-a"])?,
            [entry("one", "global"), entry("two", "global")]
        );
        assert_eq!(
            list(&outside, &["-a", "-O", "bob"])?,
            [entry("two", "global")]
        );
        assert_eq!(list(&outside, &["-O", "bob", "-a"])?.len(), 1);
        for bad in [["-a", "-a"], ["-a", "extra"]] {
            let args = [&["sidequest", "list"][..], &bad].concat();
            assert_ne!(first.raw(&args).0, 0, "{args:?}");
        }
        Ok(())
    }

    /// `set` only saves a profile template. `apply` is the step that gives it an effect.
    #[test]
    fn p8_repo_defaults_apply_writes_only_missing_workspace_values() -> TestResult {
        let fixture = OracleFixture::new("p8-repo-defaults")?;
        let run = |args: &[&str], wanted: i32| -> TestResult<Value> {
            let (code, out, err) = fixture.raw(args);
            assert_eq!(code, wanted, "{args:?}: {out} {err}");
            Ok(serde_json::from_str(&out)?)
        };
        let actions = |value: &Value| -> Vec<(String, String, String)> {
            let text =
                |record: &Value, name: &str| record[name].as_str().unwrap_or_default().to_owned();
            value["data"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|record| {
                    (
                        text(record, "key"),
                        text(record, "value"),
                        text(record, "action"),
                    )
                })
                .collect()
        };
        let apply = ["config", "repo-defaults", "apply"];
        let preview = ["config", "repo-defaults", "apply", "-n"];
        // The fixture starts with an origin.
        Repository::open(&fixture.root)?.remote_delete("origin")?;
        let no_origin = run(&apply, 1)?;
        assert!(no_origin["error"]
            .as_str()
            .is_some_and(|error| error.contains("no origin remote")));

        Repository::open(&fixture.root)?.remote("origin", "git@github.com:owner/repo.git")?;
        assert_eq!(actions(&run(&apply, 0)?), []);
        for (pattern, key, value) in [
            ("github.com/owner/*", "sidequest.root", "first"),
            ("github.com/owner/*", "sidequest.setup", "off"),
            ("https://github.com/owner/repo", "sidequest.root", "second"),
            ("github.com/other/*", "sidequest.sparse", "docs"),
        ] {
            run(
                &["config", "repo-defaults", "set", "-p", pattern, key, value],
                0,
            )?;
        }
        run(&["config", "set", "sidequest.setup", "auto"], 0)?;
        let config = fixture.root.join(".sd").join("config.json");
        let before = fs::read(&config)?;
        let rows = |action: &str| {
            [
                ("sidequest.root", "second", action),
                ("sidequest.setup", "off", "skip-existing"),
            ]
            .map(|(key, value, action)| (key.to_owned(), value.to_owned(), action.to_owned()))
        };
        assert_eq!(actions(&run(&preview, 0)?), rows("would-apply"));
        assert_eq!(fs::read(&config)?, before, "preview must not write");
        assert_eq!(actions(&run(&apply, 0)?), rows("applied"));
        let read = |key: &str| run(&["config", "get", key, "-e"], 0);
        assert_eq!(read("sidequest.root")?["data"][0]["value"], "second");
        assert_eq!(read("sidequest.setup")?["data"][0]["value"], "auto");
        let applied = fs::read(&config)?;
        assert_eq!(actions(&run(&apply, 0)?), rows("skip-existing"));
        assert_eq!(
            fs::read(&config)?,
            applied,
            "a repeated apply must not write"
        );

        // `-n` must never let another operation write.
        run(&["config", "set", "sidequest.setup", "off", "-n"], 1)?;
        assert_eq!(fs::read(&config)?, applied);
        Ok(())
    }

    /// Calls for the published switches that no help example uses. Each switch must be in an
    /// example or in this list, so a switch with no code cannot be published.
    const SWITCH_CALLS: &[&str] = &[
        "doctor -w missing-directory",
        "repair -p",
        "opened -a",
        "move -f tracked.txt moved.txt",
        "revert -c default",
        "revert -f tracked.txt",
        "assign -c default -d text tracked.txt",
        "assign -c default -x -i -T paths.txt -0",
        "resolve tracked.txt -r base",
        "merge -f topic",
        "stream bind origin/main -k",
        "stream compact -t 100 -f",
        "diff -c default",
        "tdiff -c HEAD",
        "tdiff ... -m 1",
        "submit -c default -d text",
        "submit -d text -x -i -T paths.txt -0",
        "submit -n -p -T paths.txt -e none -s none -b main -d text",
        "submit -p -T paths.txt -A token -E id -d text",
        "push -s HEAD -E id",
        "status -s",
        "config list -e",
        "journal -m 1 -s 2025-01-01T00:00:00Z -v submit -t ok",
        "sync -R origin -f",
        "rewind -f tracked.txt@HEAD",
        "filelog -m 1 tracked.txt",
        "sidequest start other -l quests -s off",
        "sidequest metadata other -u key",
        "sidequest finish other -d text",
    ];

    /// `vdiff` opens a window, and the window tests cover it.
    const NOT_RUN: &[&str] = &["vdiff"];

    /// Splits an example into arguments. A comment in parentheses or a pipe ends the command.
    fn example_args(example: &str) -> Vec<String> {
        let mut args = Vec::new();
        let mut current = String::new();
        let mut quote = None;
        for character in example.chars() {
            match (quote, character) {
                (Some(open), _) if open == character => quote = None,
                (None, '\'' | '"') => quote = Some(character),
                (None, ' ') => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                (None, '(' | '|') if current.is_empty() => return args,
                _ => current.push(character),
            }
        }
        if !current.is_empty() {
            args.push(current);
        }
        args
    }

    /// An example can fail because its file or stream does not exist. It must not fail because
    /// the command does not know its own documented form.
    fn has_no_code(output: &str) -> bool {
        let output = output.to_lowercase();
        output.contains("\"soda: usage:")
            || output.contains("\"usage:")
            || output.contains("unexpected argument")
            || output.split("unknown ").skip(1).any(|rest| {
                let mut words = rest.split(|character: char| !character.is_ascii_alphabetic());
                // Some messages name the command first, for example "unknown metadata flag".
                words.by_ref().take(5).any(|word| {
                    matches!(
                        word,
                        "switch"
                            | "flag"
                            | "option"
                            | "argument"
                            | "operation"
                            | "command"
                            | "subcommand"
                            | "topic"
                    )
                })
            })
    }

    #[test]
    fn p8_no_code_rule_finds_the_known_cases() {
        for output in [
            r#"{"error":"soda: usage: diff [<path>...]"}"#,
            r#"{"error":"soda: unknown metadata flag -i"}"#,
            r#"{"error":"soda: unknown repo-defaults operation \"apply\"."}"#,
            r#"{"error":"soda: unknown 'sd sidequest' subcommand 'x'."}"#,
            "unknown topic: edit",
        ] {
            assert!(has_no_code(output), "{output}");
        }
        for output in [
            r#"{"error":"soda: unknown stream feature-x"}"#,
            r#"{"error":"soda: unknown changelist <cl>"}"#,
        ] {
            assert!(!has_no_code(output), "{output}");
        }
    }

    /// The help showed four features that had no code. Run each documented call to prevent that.
    #[test]
    fn p8_every_documented_call_and_switch_has_code() -> TestResult {
        let fixture = OracleFixture::new("p8-documented")?;
        let (_, schema, _) = fixture.raw(&["schema"]);
        fs::write(fixture.root.join("paths.txt"), "tracked.txt\0")?;
        let healthy = FolderImage::save(&fixture.base);
        let schema: Value = serde_json::from_str(&schema)?;
        let mut failures = Vec::new();
        let mut calls = 0;
        for command in schema["commands"].as_array().expect("commands") {
            let path = command["path"]
                .as_array()
                .expect("path")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            if NOT_RUN.contains(&path.as_str()) {
                continue;
            }
            let belongs = |call: &str| {
                call.strip_prefix(&path)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
            };
            let strings = |value: &Value| -> Vec<String> {
                value.as_str().map(str::to_owned).into_iter().collect()
            };
            let mut documented: Vec<String> = Vec::new();
            for example in command["examples"].as_array().into_iter().flatten() {
                documented.extend(strings(example));
            }
            for example in command["labeledExamples"].as_array().into_iter().flatten() {
                documented.extend(strings(&example["command"]));
            }
            assert!(!documented.is_empty(), "{path} has no example");
            documented.extend(
                SWITCH_CALLS
                    .iter()
                    .filter(|call| belongs(call))
                    .map(|call| (*call).to_owned()),
            );
            let mut parsed: Vec<Vec<String>> = documented
                .iter()
                .map(|call| example_args(call.strip_prefix("sd ").unwrap_or(call)))
                .collect();
            parsed.sort();
            parsed.dedup();
            // Only the preview can run, because `update` replaces the installed binary.
            parsed.retain(|args| args.as_slice() != ["update"]);
            for flag in command["input"]["flags"].as_array().into_iter().flatten() {
                let name = flag["name"].as_str().expect("flag name");
                // The `tdiff -i` example reads a pipe. tests/cases/review_tdiff_captured.rs runs it.
                let piped = path == "tdiff" && name == "-i";
                if !piped && !parsed.iter().any(|args| args.iter().any(|arg| arg == name)) {
                    failures.push(format!("{path} {name}: no example or SWITCH_CALLS entry"));
                }
            }

            // One example must not change the result of an example of another command.
            healthy.restore();
            for args in &mut parsed {
                // `-T -` reads the standard input of the test program.
                if let Some(index) = args.iter().position(|arg| arg == "-T") {
                    args[index + 1] = "paths.txt".to_owned();
                }
                // The in-process CLI resolves a relative `-o` against the test program's directory,
                // so an example would write into this repository.
                if let Some(index) = args.iter().position(|arg| arg == "-o") {
                    let name = args[index + 1]
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or("output");
                    args[index + 1] = fixture.base.join(name).to_string_lossy().into_owned();
                }
                let args: Vec<_> = args.iter().map(String::as_str).collect();
                let (code, stdout, stderr) = fixture.raw(&args);
                calls += 1;
                let output = stdout + &stderr;
                if code != 0 && has_no_code(&output) {
                    failures.push(format!("sd {}: {}", args.join(" "), output.trim()));
                }
            }
        }
        assert!(calls > 200, "only {calls} calls");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }

    /// Every command must refuse a switch that the catalog does not publish. Before 1.29.0 some
    /// parsers took it as a name, so `sd init -j` created a directory.
    #[test]
    fn p8_every_command_refuses_an_unpublished_switch() -> TestResult {
        let fixture = OracleFixture::new("p8-unpublished-switch")?;
        let (code, stdout, stderr) = fixture.raw(&["schema"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let schema: Value = serde_json::from_str(&stdout)?;
        let commands = schema["commands"].as_array().expect("commands");
        assert!(commands.len() > 50, "{}", commands.len());
        for command in commands {
            let path: Vec<_> = command["path"]
                .as_array()
                .expect("path")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let mut args = path.clone();
            args.push("-j");
            let (code, stdout, stderr) = fixture.raw(&args);
            // `help` writes its errors to stderr.
            let output = stdout + &stderr;
            assert_ne!(code, 0, "{args:?}\n{output}");
            assert!(output.contains("unknown switch -j"), "{args:?}\n{output}");
        }
        Ok(())
    }

    /// The documented `-e` must work through the public CLI, which rejects every long flag.
    #[test]
    fn p8_sidequest_start_binds_to_an_existing_pr_stream_with_e() -> TestResult {
        let fixture = OracleFixture::new("p8-existing-stream")?;
        for args in [
            &["stream", "create", "review"][..],
            &["stream", "switch", "default"],
        ] {
            let (code, stdout, stderr) = fixture.raw(args);
            assert_eq!(code, 0, "{stdout}\n{stderr}");
        }
        let children = fixture
            .base
            .join("sidequests")
            .to_string_lossy()
            .into_owned();
        let start = |name: &str| {
            fixture.raw(&[
                "sidequest",
                "start",
                name,
                "-l",
                &children,
                "-s",
                "off",
                "-e",
                "review",
            ])
        };
        let (code, stdout, _) = start("unbound");
        assert_ne!(code, 0, "{stdout}");
        assert!(
            stdout.contains("stream review is not PR-backed"),
            "{stdout}"
        );

        let streams_path = fixture.root.join(".sd/streams.json");
        let mut streams: Value = serde_json::from_slice(&fs::read(&streams_path)?)?;
        streams["streams"]["review"]["remoteBranch"] = "review".into();
        streams["streams"]["review"]["pr"] =
            serde_json::json!({ "sourceRef": "refs/heads/review" });
        fs::write(&streams_path, serde_json::to_vec_pretty(&streams)?)?;
        let (code, stdout, stderr) = start("bound");
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let envelope: Value = serde_json::from_str(&stdout)?;
        assert_eq!(envelope["data"][0]["stream"], "review", "{envelope}");
        assert!(Path::new(&children).join("bound/tracked.txt").is_file());
        Ok(())
    }

    #[test]
    fn p8_doctor_fix_drops_only_the_invalid_setting() -> TestResult {
        let fixture = OracleFixture::new("p8-invalid-setting")?;
        let path = fixture.root.join(".sd/config.json");
        let mut config = json!({ "version": 1, "commit": { "blocked": "true" } });
        let valid = config.clone();
        config["doctor"] = json!({ "indexLockStaleHours": "text" });
        let damaged = serde_json::to_vec(&config)?;
        fs::write(&path, &damaged)?;

        let (code, stdout, stderr) = fixture.raw(&["doctor", "fix"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let result: Value = serde_json::from_str(&stdout)?;
        let backup = result["data"][0]["backup"].as_str().ok_or("backup")?;
        assert_eq!(
            fs::read(Path::new(backup).join(".sd/config.json"))?,
            damaged
        );
        let repaired: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert!(repaired["doctor"]["indexLockStaleHours"].is_null());
        for (key, value) in valid.as_object().ok_or("config object")? {
            assert_eq!(&repaired[key], value, "{key}: {repaired}");
        }
        Ok(())
    }

    #[test]
    fn p8_sidequest_command_captured_in_journal() -> TestResult {
        let fixture = OracleFixture::new("p8-sq-journal")?;

        let (code, stdout, stderr) = fixture.raw(&["sidequest", "list"]);
        assert_eq!(
            code, 0,
            "sidequest list failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );

        let (code, stdout, stderr) = fixture.raw(&["journal", "-m", "20"]);
        assert_eq!(
            code, 0,
            "journal failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        let envelope: Value = serde_json::from_str(&stdout)?;
        assert_eq!(envelope["ok"], true, "{envelope}");
        let operations = envelope["data"]["operations"]
            .as_array()
            .ok_or_else(|| format!("journal operations array missing: {envelope}"))?;
        assert!(
            operations.iter().any(|operation| {
                operation["command"] == "sidequest" && operation["status"] == "ok"
            }),
            "missing succeeded sidequest journal operation: {envelope}"
        );
        Ok(())
    }

    #[test]
    fn p8_finish_recovery_rejects_unproven_fold_without_state_writes() -> TestResult {
        let fixture = OracleFixture::new("p8-finish-recovery")?;
        let children = fixture.base.join("sidequests");
        let (code, stdout, stderr) = fixture.raw(&[
            "-g",
            "sidequest.integrationMode=merge",
            "sidequest",
            "start",
            "guarded-finish",
            "-l",
            children.to_str().ok_or("UTF-8 sidequest root")?,
            "-s",
            "off",
        ]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let native = Repository::open(&fixture.root)?;
        let head = native.head()?.target().ok_or("origin commit")?;
        let index = fs::read(native.path().join("index"))?;
        let registry_path = soda_rs::sidequest_registry::registry_path(&fixture.home);
        let registry = fs::read(&registry_path)?;
        for preview in [true, false] {
            let commit = head.to_string();
            let mut args = vec!["sidequest", "finish", "guarded-finish", "-t", &commit];
            if preview {
                args.push("-n");
            }
            let (code, stdout, stderr) = fixture.raw(&args);
            assert_eq!(code, 1, "{stdout}\n{stderr}");
            let result: Value = serde_json::from_str(&stdout)?;
            assert!(
                result["error"]
                    .as_str()
                    .ok_or("recovery error")?
                    .contains("not the recorded sidequest's existing fold"),
                "{result}"
            );
            assert_eq!(native.head()?.target(), Some(head));
            assert_eq!(fs::read(native.path().join("index"))?, index);
            assert_eq!(fs::read(&registry_path)?, registry);
            assert_eq!(fs::read(fixture.root.join("tracked.txt"))?, b"base\n");
        }
        Ok(())
    }
}

/// The handlers themselves reject long names, not only the public argument check.
#[test]
fn p5_p8_command_handlers_accept_only_single_letter_switches(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "soda-p5_p8_command_handlers_accept_only_single_letter_switches-{}",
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
    assert!(soda_rs::schema::run(&args(&["-s"]), "0", 0).is_ok());
    let error = soda_rs::schema::run(&args(&["--summary"]), "0", 0).unwrap_err();
    assert!(
        format!("{error:?}").contains("unknown schema flag"),
        "{error:?}"
    );
    for (command, flag) in [
        ("rewind", "--dry-run"),
        ("rewind", "--force"),
        ("clean", "--dry-run"),
        ("clean", "--ignored"),
    ] {
        let error = soda_rs::stream_ops::run(command, &args(&[flag]), &root).unwrap_err();
        assert!(
            error.to_string().contains("option"),
            "{command} {flag}: {error}"
        );
    }
    fs::remove_dir_all(&root)?;
    Ok(())
}
