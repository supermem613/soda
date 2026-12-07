use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt::Debug;
use std::fs;
use std::hash::Hash;
use std::io;
use std::path::{Path, PathBuf};

/// Describes one state-machine law and the authority that establishes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Law {
    pub id: String,
    pub path_id: String,
    pub statement: String,
    pub authority: String,
    pub limits: Vec<String>,
}

/// Identifies a single failed law check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LawViolation {
    pub law_id: String,
    pub detail: String,
    pub step_index: usize,
}

/// Supplies bounded state transition semantics for the BFS oracle.
pub trait StateMachine {
    type State: Clone + Eq + Hash + Debug;
    type Action: Clone + Debug;

    fn initial_states(&self) -> Vec<Self::State>;
    fn available_actions(&self, state: &Self::State) -> Vec<Self::Action>;
    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State;
    fn check_invariants(&self, state: &Self::State, step_index: usize) -> Vec<LawViolation>;
}

/// Summarizes a bounded BFS exploration that found no violation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BfsReport {
    pub visited_states: usize,
    pub max_depth_reached: usize,
    pub transitions_explored: usize,
}

/// Captures the shortest action trace that reaches a law violation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BfsCounterexample<A: Clone + Debug> {
    pub trace: Vec<A>,
    pub violation: LawViolation,
}

/// Explores reachable states breadth first and stops at the shortest violation.
pub fn explore_bfs<M: StateMachine>(
    model: &M,
    max_states: usize,
    max_depth: usize,
) -> Result<BfsReport, BfsCounterexample<M::Action>> {
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();
    let mut visited_count = 0usize;
    let mut max_depth_reached = 0usize;
    let mut transitions = 0usize;

    for initial in model.initial_states() {
        if visited_count >= max_states {
            break;
        }
        if visited.insert(initial.clone()) {
            visited_count += 1;
            queue.push_back((initial.clone(), Vec::new(), 0usize));
            if let Some(violation) = model.check_invariants(&initial, 0).into_iter().next() {
                return Err(BfsCounterexample {
                    trace: Vec::new(),
                    violation,
                });
            }
        }
    }

    while let Some((state, trace, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        for action in model.available_actions(&state) {
            if visited_count >= max_states {
                break;
            }
            transitions += 1;
            let next = model.step(&state, &action);
            let next_depth = depth + 1;
            let mut next_trace = trace.clone();
            next_trace.push(action);
            max_depth_reached = max_depth_reached.max(next_depth);
            if let Some(violation) = model.check_invariants(&next, next_depth).into_iter().next() {
                return Err(BfsCounterexample {
                    trace: next_trace,
                    violation,
                });
            }
            if visited.insert(next.clone()) {
                visited_count += 1;
                queue.push_back((next, next_trace, next_depth));
            }
        }
        if visited_count >= max_states {
            break;
        }
    }

    Ok(BfsReport {
        visited_states: visited_count,
        max_depth_reached,
        transitions_explored: transitions,
    })
}

/// Verifies that a calibration failure is real and matches the requested law.
pub fn assert_calibration_fails<F>(name: &str, expected_law_id: &str, run: F)
where
    F: FnOnce() -> Result<(), LawViolation>,
{
    match run() {
        Err(violation) if violation.law_id == expected_law_id => {}
        Err(violation) => panic!(
            "calibration {name} violated {}, expected {expected_law_id}: {}",
            violation.law_id, violation.detail
        ),
        Ok(()) => panic!("calibration {name} unexpectedly passed"),
    }
}

/// Deterministic SplitMix64 pseudo-random number generator.
#[derive(Clone, Debug)]
pub struct Prng {
    state: u64,
}

impl Prng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D049BB_133111EB);
        value ^ (value >> 31)
    }

    pub fn gen_range(&mut self, upper: u64) -> u64 {
        if upper == 0 {
            0
        } else {
            self.next_u64() % upper
        }
    }
}

/// Compares a deterministic model transition with an observed system transition.
pub trait OracleDriver {
    type ModelState: Clone;
    type Action: Clone;
    type Observed;

    fn reset(&mut self) {}
    fn apply_model(&mut self, model_state: &mut Self::ModelState, action: &Self::Action);
    fn apply_system(&mut self, action: &Self::Action) -> Self::Observed;
    fn check_step(
        &self,
        model_state: &Self::ModelState,
        observed: &Self::Observed,
    ) -> Result<(), LawViolation>;
}

/// Runs an action history through model and system and returns the first violation.
pub fn run_history<D: OracleDriver>(
    driver: &mut D,
    initial: D::ModelState,
    actions: &[D::Action],
) -> Result<(), LawViolation> {
    driver.reset();
    let mut model_state = initial;
    for (step_index, action) in actions.iter().enumerate() {
        driver.apply_model(&mut model_state, action);
        let observed = driver.apply_system(action);
        if let Err(mut violation) = driver.check_step(&model_state, &observed) {
            violation.step_index = step_index;
            return Err(violation);
        }
    }
    Ok(())
}

/// Removes failing history elements until no further removal preserves the same law.
pub fn shrink_history<D: OracleDriver>(
    driver: &mut D,
    initial: D::ModelState,
    actions: &[D::Action],
) -> Result<(Vec<D::Action>, LawViolation), String> {
    let expected = match run_history(driver, initial.clone(), actions) {
        Err(violation) => violation,
        Ok(()) => return Err("history is not failing".to_owned()),
    };
    let mut candidates = actions.to_vec();
    loop {
        let mut changed = false;
        let mut index = 0usize;
        while index < candidates.len() {
            let mut reduced = candidates.clone();
            reduced.remove(index);
            match run_history(driver, initial.clone(), &reduced) {
                Err(violation) if violation.law_id == expected.law_id => {
                    candidates = reduced;
                    changed = true;
                }
                _ => index += 1,
            }
        }
        if !changed {
            break;
        }
    }
    match run_history(driver, initial, &candidates) {
        Err(violation) if violation.law_id == expected.law_id => Ok((candidates, violation)),
        Err(violation) => Err(format!(
            "shrunk history changed Law ID from {} to {}",
            expected.law_id, violation.law_id
        )),
        Ok(()) => Err("shrunk history unexpectedly passes".to_owned()),
    }
}

/// Tracks named model branches and laws reached during replay.
#[derive(Clone, Debug, Default)]
pub struct ReachabilityTracker {
    reached: BTreeSet<String>,
}

impl ReachabilityTracker {
    pub fn new() -> Self {
        Self {
            reached: BTreeSet::new(),
        }
    }

    pub fn record(&mut self, name: impl Into<String>) {
        self.reached.insert(name.into());
    }

    pub fn record_branch(&mut self, name: impl Into<String>) {
        self.record(name);
    }

    pub fn record_law(&mut self, law_id: impl Into<String>) {
        self.record(law_id);
    }

    pub fn assert_all_reached(&self, targets: &[&str]) -> Result<(), String> {
        let missing = targets
            .iter()
            .filter(|target| !self.reached.contains(**target))
            .copied()
            .collect::<Vec<_>>();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!("unreached targets: {}", missing.join(", ")))
        }
    }

    pub fn reached(&self) -> &BTreeSet<String> {
        &self.reached
    }
}

/// A filesystem mutation detected between two tree snapshots.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WriteEvent {
    Created(String),
    Modified(String),
    Deleted(String),
}

/// Relative paths mapped to FNV-1a digests and exact file lengths.
pub type TreeDigests = BTreeMap<PathBuf, (u64, u64)>;

fn fnv1a64(data: &[u8]) -> u64 {
    let mut digest = 0xcbf29ce484222325u64;
    for byte in data {
        digest ^= u64::from(*byte);
        digest = digest.wrapping_mul(0x100000001b3);
    }
    digest
}

fn snapshot_directory(root: &Path, directory: &Path, digests: &mut TreeDigests) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            snapshot_directory(root, &path, digests)?;
        } else if metadata.is_file() {
            let bytes = fs::read(&path)?;
            let relative = path
                .strip_prefix(root)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
            digests.insert(
                relative.to_path_buf(),
                (fnv1a64(&bytes), bytes.len() as u64),
            );
        }
    }
    Ok(())
}

/// Captures relative file digests and lengths beneath a directory.
pub fn snapshot_tree_digests(root: &Path) -> io::Result<TreeDigests> {
    let mut digests = BTreeMap::new();
    snapshot_directory(root, root, &mut digests)?;
    Ok(digests)
}

/// Computes created, modified, and deleted relative file events.
pub fn diff_tree_digests(before: &TreeDigests, after: &TreeDigests) -> Vec<WriteEvent> {
    let mut paths = BTreeSet::new();
    paths.extend(before.keys().cloned());
    paths.extend(after.keys().cloned());
    let mut events = Vec::new();
    for path in paths {
        match (before.get(&path), after.get(&path)) {
            (None, Some(_)) => {
                events.push(WriteEvent::Created(path.to_string_lossy().into_owned()))
            }
            (Some(before_digest), Some(after_digest)) if before_digest != after_digest => {
                events.push(WriteEvent::Modified(path.to_string_lossy().into_owned()));
            }
            (Some(_), None) => {
                events.push(WriteEvent::Deleted(path.to_string_lossy().into_owned()))
            }
            _ => {}
        }
    }
    events
}
