use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

use crate::support::oracle::{
    assert_calibration_fails, diff_tree_digests, explore_bfs, run_history, shrink_history,
    snapshot_tree_digests, Law, LawViolation, OracleDriver, Prng, ReachabilityTracker,
    StateMachine, WriteEvent,
};

#[derive(Debug, Deserialize)]
struct Registry {
    version: u32,
    core_paths: Vec<String>,
    guard_paths: Vec<String>,
    paths: Vec<GoldenPath>,
}

#[derive(Debug, Deserialize)]
struct GoldenPath {
    id: String,
    name: String,
    commands: Vec<String>,
    entry_points: Vec<String>,
    mutated_state: Vec<String>,
    owner_files: Vec<String>,
    spec_module: String,
    spec_filter: String,
    e2e_filter: String,
    fuzz_filter: String,
    drift_watch_files: Vec<String>,
}

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn ensure_relative_exists(root: &Path, relative: &str) {
    let path = root.join(relative);
    assert!(
        path.exists(),
        "golden_paths.json references missing path: {relative}"
    );
}

#[test]
fn golden_registry_is_complete_and_all_references_exist() {
    let root = repo_root();
    let bytes =
        fs::read(root.join("golden_paths.json")).expect("golden_paths.json must be readable");
    let registry: Registry =
        serde_json::from_slice(&bytes).expect("golden_paths.json must be valid JSON");

    assert_eq!(registry.version, 1);
    assert_eq!(registry.paths.len(), 8);

    // WHY: Query the compiled integration test binary itself so removing #[test] or renaming a test breaks this guard immediately.
    let current_exe = std::env::current_exe().expect("current integration test binary");
    let listed = std::process::Command::new(&current_exe)
        .args(["--list", "--format", "terse"])
        .output()
        .expect("list compiled integration tests");
    assert!(
        listed.status.success(),
        "failed to list compiled tests: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let compiled_tests: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.strip_suffix(": test").map(str::to_owned))
        .collect();
    assert!(
        !compiled_tests.is_empty(),
        "expected compiled integration tests from --list"
    );

    let mut ids = Vec::new();
    let mut commands = Vec::new();
    for golden in &registry.paths {
        assert!(
            ["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"].contains(&golden.id.as_str()),
            "unexpected golden path ID: {}",
            golden.id
        );
        assert!(!golden.name.is_empty());
        assert!(!golden.commands.is_empty());
        assert!(!golden.owner_files.is_empty());
        let expected_spec = match golden.id.as_str() {
            "P1" | "P2" | "P3" | "P4" => "tests/cases/golden_specs_p1_p4.rs",
            "P5" | "P6" | "P7" | "P8" => "tests/cases/golden_specs_p5_p8.rs",
            other => panic!("unexpected golden path ID: {other}"),
        };
        assert_eq!(golden.spec_module, expected_spec);
        assert!(!golden.entry_points.is_empty());
        assert!(!golden.mutated_state.is_empty());
        assert!(!golden.spec_filter.is_empty());
        assert!(!golden.e2e_filter.is_empty());
        assert!(!golden.fuzz_filter.is_empty());
        assert!(!golden.drift_watch_files.is_empty());
        ids.push(golden.id.as_str());
        commands.extend(golden.commands.iter().cloned());

        for relative in &golden.owner_files {
            ensure_relative_exists(root, relative);
        }
        for relative in &golden.drift_watch_files {
            assert!(
                golden.owner_files.iter().any(|owner| owner == relative),
                "{} drift_watch_files entry {} is not an owner_file",
                golden.id,
                relative
            );
            ensure_relative_exists(root, relative);
        }
        ensure_relative_exists(root, &golden.spec_module);
        for relative in &golden.entry_points {
            ensure_relative_exists(root, relative);
        }

        let spec_matches = compiled_tests
            .iter()
            .filter(|name| name.contains(&golden.spec_filter))
            .count();
        assert!(
            spec_matches >= 2,
            "{} spec_filter '{}' matched {} compiled tests; expected spec BFS + oracle write-trace",
            golden.id,
            golden.spec_filter,
            spec_matches
        );
        let e2e_matches = compiled_tests
            .iter()
            .filter(|name| name.contains(&golden.e2e_filter))
            .count();
        assert!(
            e2e_matches >= 1,
            "{} e2e_filter '{}' matched 0 compiled tests",
            golden.id,
            golden.e2e_filter
        );
        let fuzz_matches = compiled_tests
            .iter()
            .filter(|name| name.contains(&golden.fuzz_filter))
            .count();
        assert!(
            fuzz_matches >= 1,
            "{} fuzz_filter '{}' matched 0 compiled tests",
            golden.id,
            golden.fuzz_filter
        );
    }

    let mut sorted_ids = ids.clone();
    sorted_ids.sort();
    sorted_ids.dedup();
    assert_eq!(sorted_ids.len(), 8);

    let mut sorted_commands = commands.clone();
    sorted_commands.sort();
    let command_count = sorted_commands.len();
    sorted_commands.dedup();
    assert_eq!(command_count, 85);
    assert_eq!(sorted_commands.len(), 85);

    for relative in &registry.core_paths {
        ensure_relative_exists(root, relative);
    }
    for relative in &registry.guard_paths {
        ensure_relative_exists(root, relative);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CounterState(u32);

#[derive(Clone, Debug)]
enum CounterAction {
    Increment,
}

struct ValidCounter;

impl StateMachine for ValidCounter {
    type State = CounterState;
    type Action = CounterAction;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![CounterState(0)]
    }

    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
        if state.0 < 3 {
            vec![CounterAction::Increment]
        } else {
            Vec::new()
        }
    }

    fn step(&self, state: &Self::State, _action: &Self::Action) -> Self::State {
        CounterState(state.0 + 1)
    }

    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
        if state.0 > 3 {
            vec![LawViolation {
                law_id: "valid-counter-upper-bound".to_owned(),
                detail: "valid counter exceeded 3".to_owned(),
                step_index,
            }]
        } else {
            Vec::new()
        }
    }
}

struct BrokenCounter;

impl StateMachine for BrokenCounter {
    type State = CounterState;
    type Action = CounterAction;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![CounterState(0)]
    }

    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action> {
        if state.0 < 4 {
            vec![CounterAction::Increment]
        } else {
            Vec::new()
        }
    }

    fn step(&self, state: &Self::State, _action: &Self::Action) -> Self::State {
        CounterState(state.0 + 1)
    }

    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation> {
        if state.0 >= 3 {
            vec![LawViolation {
                law_id: "broken-counter-upper-bound".to_owned(),
                detail: "broken counter reached 3".to_owned(),
                step_index,
            }]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn bounded_bfs_finds_shortest_counterexample() {
    let report = explore_bfs(&ValidCounter, 16, 8).expect("valid counter must finish");
    assert_eq!(report.visited_states, 4);
    assert_eq!(report.max_depth_reached, 3);

    let counterexample = explore_bfs(&BrokenCounter, 16, 8).expect_err("broken counter must fail");
    assert_eq!(
        counterexample.violation.law_id,
        "broken-counter-upper-bound"
    );
    assert_eq!(counterexample.trace.len(), 3);
}

struct MultiInitCounter;

impl StateMachine for MultiInitCounter {
    type State = CounterState;
    type Action = CounterAction;

    fn initial_states(&self) -> Vec<Self::State> {
        vec![CounterState(0), CounterState(1), CounterState(2)]
    }

    fn available_actions(&self, _state: &Self::State) -> Vec<Self::Action> {
        Vec::new()
    }

    fn step(&self, state: &Self::State, _action: &Self::Action) -> Self::State {
        state.clone()
    }

    fn check_invariants(&self, _state: &Self::State, _step_index: usize) -> Vec<LawViolation> {
        Vec::new()
    }
}

#[test]
fn bounded_bfs_enforces_max_states_across_multiple_initial_states() {
    let report = explore_bfs(&MultiInitCounter, 1, 4).expect("bounded initial states must succeed");
    assert_eq!(report.visited_states, 1);
}

#[test]
fn calibration_fails_only_for_the_expected_law() {
    assert_calibration_fails("counter-upper-bound", "broken-counter-upper-bound", || {
        match explore_bfs(&BrokenCounter, 16, 8) {
            Err(counterexample) => Err(counterexample.violation),
            Ok(_) => Ok(()),
        }
    });

    let passed = catch_unwind(AssertUnwindSafe(|| {
        assert_calibration_fails("unexpected-pass", "never-fired", || Ok(()));
    }));
    assert!(
        passed.is_err(),
        "calibration unexpectedly passing must panic"
    );

    let wrong_law = catch_unwind(AssertUnwindSafe(|| {
        assert_calibration_fails("wrong-law", "expected-law", || {
            Err(LawViolation {
                law_id: "different-law".to_owned(),
                detail: "wrong law".to_owned(),
                step_index: 1,
            })
        });
    }));
    assert!(
        wrong_law.is_err(),
        "calibration with the wrong Law ID must panic"
    );
}

#[derive(Clone, Debug)]
struct HistoryDriver;

impl OracleDriver for HistoryDriver {
    type ModelState = u32;
    type Action = u32;
    type Observed = u32;

    fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action) {
        *model_state = model_state.wrapping_add(*action);
    }

    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
        *action
    }

    fn check_step(
        &self,
        model_state: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation> {
        if *model_state >= 1 && *observed == 1 {
            Err(LawViolation {
                law_id: "history-one-was-applied".to_owned(),
                detail: "one action reached the system".to_owned(),
                step_index: 0,
            })
        } else {
            Ok(())
        }
    }
}

#[test]
fn history_shrinks_to_a_small_failing_sequence() {
    let mut actions = vec![0u32; 11];
    actions.push(1u32);

    let mut driver = HistoryDriver;
    let (shrunk, violation) =
        shrink_history(&mut driver, 0u32, &actions).expect("12-action history must shrink");
    assert!(shrunk.len() <= 3);
    assert_eq!(violation.law_id, "history-one-was-applied");
    assert_eq!(
        run_history(&mut driver, 0u32, &shrunk)
            .expect_err("shrunk history must fail")
            .law_id,
        "history-one-was-applied"
    );
}

#[derive(Default)]
struct StatefulTwoStepDriver {
    system_steps: Vec<u32>,
}

impl OracleDriver for StatefulTwoStepDriver {
    type ModelState = Vec<u32>;
    type Action = u32;
    type Observed = Vec<u32>;

    fn reset(&mut self) {
        self.system_steps.clear();
    }

    fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action) {
        model_state.push(*action);
    }

    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed {
        self.system_steps.push(*action);
        self.system_steps.clone()
    }

    fn check_step(
        &self,
        model_state: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation> {
        if model_state == observed && observed.windows(2).any(|pair| pair == [1, 2]) {
            Err(LawViolation {
                law_id: "stateful-pair-1-2".to_owned(),
                detail: "observed consecutive 1 then 2".to_owned(),
                step_index: 0,
            })
        } else {
            Ok(())
        }
    }
}

#[test]
fn shrink_history_resets_stateful_system_between_candidates() {
    let actions = vec![0, 0, 1, 2, 0, 0];
    let mut driver = StatefulTwoStepDriver::default();
    let (shrunk, violation) =
        shrink_history(&mut driver, Vec::new(), &actions).expect("stateful history must shrink");
    assert_eq!(shrunk, vec![1, 2]);
    assert_eq!(violation.law_id, "stateful-pair-1-2");
    assert_eq!(
        run_history(&mut driver, Vec::new(), &shrunk)
            .expect_err("replayed shrunk history must still fail")
            .law_id,
        "stateful-pair-1-2"
    );
}

#[test]
fn reachability_reports_hit_and_missed_targets() {
    let mut reached = ReachabilityTracker::new();
    reached.record_branch("branch-a");
    reached.record_law("LAW-A");
    assert!(reached.reached().contains("branch-a"));
    assert!(reached.reached().contains("LAW-A"));
    assert!(reached.assert_all_reached(&["branch-a", "LAW-A"]).is_ok());
    let missed = reached
        .assert_all_reached(&["branch-a", "branch-b"])
        .expect_err("missing branch-b must fail");
    assert!(missed.contains("branch-b"));
}

fn temp_tree(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "soda-golden-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

#[test]
fn tree_digests_detect_created_modified_and_deleted_files() {
    let root = temp_tree("tree-diff");
    fs::create_dir_all(&root).expect("create temporary tree");
    fs::write(root.join("modified.txt"), "before").expect("write before snapshot");
    fs::write(root.join("deleted.txt"), "gone").expect("write deleted file");
    let before = snapshot_tree_digests(&root).expect("snapshot before tree");

    fs::write(root.join("modified.txt"), "after").expect("modify file");
    fs::remove_file(root.join("deleted.txt")).expect("delete file");
    fs::write(root.join("created.txt"), "new").expect("create file");
    let after = snapshot_tree_digests(&root).expect("snapshot after tree");

    let events = diff_tree_digests(&before, &after);
    assert!(events.contains(&WriteEvent::Created("created.txt".to_owned())));
    assert!(events.contains(&WriteEvent::Modified("modified.txt".to_owned())));
    assert!(events.contains(&WriteEvent::Deleted("deleted.txt".to_owned())));
    assert_eq!(events.len(), 3);

    fs::remove_dir_all(&root).expect("remove temporary tree");
}

#[test]
fn prng_and_law_types_are_available_to_oracle_users() {
    let mut prng = Prng::new(0x1234);
    let first = prng.next_u64();
    assert_ne!(first, prng.next_u64());
    assert_eq!(prng.gen_range(0), 0);

    let law = Law {
        id: "LAW-PRNG".to_owned(),
        path_id: "P8".to_owned(),
        statement: "The PRNG is deterministic".to_owned(),
        authority: "golden_paths.json".to_owned(),
        limits: vec!["bounded replay".to_owned()],
    };
    assert_eq!(law.path_id, "P8");
}

fn parse_lawgiver_semver(raw: &str) -> Result<(u64, u64, u64), String> {
    let token = raw
        .split_whitespace()
        .find_map(|part| {
            part.strip_prefix('v')
                .or(Some(part))
                .filter(|s| s.contains('.'))
        })
        .ok_or_else(|| format!("could not parse lawgiver version from `{}`", raw.trim()))?;
    let core = token.split(['-', '+']).next().unwrap_or(token);
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| format!("invalid major version in `{}`", raw.trim()))?;
    let minor = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| format!("invalid minor version in `{}`", raw.trim()))?;
    let patch = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| format!("invalid patch version in `{}`", raw.trim()))?;
    if parts.next().is_some() {
        return Err(format!(
            "unexpected extra version parts in `{}`",
            raw.trim()
        ));
    }
    Ok((major, minor, patch))
}

// Guards against local/CI Lawgiver skew: local v0.2.1 silently passed
// soda/wide-directory and soda/module-cycle while Linux CI running v0.4.0 failed.
#[test]
fn lawgiver_installed_version_matches_ci_minimum_floor() {
    const MIN_LAWGIVER_VERSION: (u64, u64, u64) = (0, 4, 0);

    assert_eq!(parse_lawgiver_semver("lawgiver v0.2.1\n"), Ok((0, 2, 1)));
    assert!(
        parse_lawgiver_semver("lawgiver v0.2.1\n").expect("parse stale") < MIN_LAWGIVER_VERSION
    );
    assert_eq!(
        parse_lawgiver_semver("lawgiver v0.4.1-rc.1\n"),
        Ok((0, 4, 1))
    );
    assert!(parse_lawgiver_semver("lawgiver unknown\n").is_err());

    let output = std::process::Command::new("lawgiver")
        .arg("-V")
        .output()
        .expect("lawgiver must be installed on PATH; upgrade via https://github.com/supermem613/lawgiver/releases/latest");
    assert!(
        output.status.success(),
        "lawgiver -V failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let installed = parse_lawgiver_semver(&stdout)
        .unwrap_or_else(|err| panic!("failed to parse installed lawgiver version: {err}"));
    assert!(
        installed >= MIN_LAWGIVER_VERSION,
        "installed lawgiver v{}.{}.{} is below CI minimum v{}.{}.{}; upgrade via https://github.com/supermem613/lawgiver/releases/latest",
        installed.0,
        installed.1,
        installed.2,
        MIN_LAWGIVER_VERSION.0,
        MIN_LAWGIVER_VERSION.1,
        MIN_LAWGIVER_VERSION.2
    );
}
