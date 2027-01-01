//! Starts each test binary as soon as Cargo has built it, while the rest of the build continues.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use super::{is_integration_test, CiTestLanes, CompiledTestBinary, TestInvocation};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum BuiltArtifact {
    Test(CompiledTestBinary),
    Program(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Lane {
    Gui,
    Main,
}

#[derive(Default)]
struct Queues {
    gui: VecDeque<TestInvocation>,
    main: VecDeque<TestInvocation>,
    shared_aux: VecDeque<TestInvocation>,
    closed: bool,
}

/// Work for the two test lanes. Each lane takes its own work first and then shared work.
#[derive(Default)]
pub(super) struct LaneQueue {
    queues: Mutex<Queues>,
    changed: Condvar,
}

impl LaneQueue {
    fn lock(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn push(&self, lanes: CiTestLanes) {
        let mut queues = self.lock();
        queues.gui.extend(lanes.gui_lane);
        queues.main.extend(lanes.main_non_gui);
        queues.shared_aux.extend(lanes.shared_aux);
        self.changed.notify_all();
    }

    /// No more work will arrive.
    pub(super) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// Drops the work that has not started.
    pub(super) fn cancel(&self) {
        *self.lock() = Queues {
            closed: true,
            ..Queues::default()
        };
        self.changed.notify_all();
    }

    /// Waits for work. Returns `None` when the queue is closed and has no work for this lane.
    pub(super) fn next(&self, lane: Lane) -> Option<TestInvocation> {
        let mut queues = self.lock();
        loop {
            let own = match lane {
                Lane::Gui => queues.gui.pop_front(),
                Lane::Main => queues.main.pop_front(),
            };
            if let Some(invocation) = own.or_else(|| queues.shared_aux.pop_front()) {
                return Some(invocation);
            }
            if queues.closed {
                return None;
            }
            queues = self
                .changed
                .wait(queues)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Queues the tests of each artifact when everything that the tests start is built.
pub(super) struct EarlyTests<'a, P> {
    queue: &'a LaneQueue,
    plan: P,
    lints: Vec<TestInvocation>,
    queued: HashSet<PathBuf>,
    waiting_for_sd: Vec<CompiledTestBinary>,
    sd_is_built: bool,
}

impl<'a, P: Fn(&[CompiledTestBinary]) -> CiTestLanes> EarlyTests<'a, P> {
    pub(super) fn new(queue: &'a LaneQueue, lints: Vec<TestInvocation>, plan: P) -> Self {
        Self {
            queue,
            plan,
            lints,
            queued: HashSet::new(),
            waiting_for_sd: Vec::new(),
            sd_is_built: false,
        }
    }

    pub(super) fn built(&mut self, artifact: BuiltArtifact) {
        match artifact {
            BuiltArtifact::Program(name) if name == "sd" => self.release_sd_tests(),
            BuiltArtifact::Program(name) if name == "soda-lints" => self.queue_lints(),
            BuiltArtifact::Program(_) => {}
            // These tests start `target/debug/sd.exe`, which can be absent or old before this build.
            BuiltArtifact::Test(binary)
                if !self.sd_is_built
                    && binary.package_name == "soda-windows"
                    && is_integration_test(&binary) =>
            {
                self.waiting_for_sd.push(binary);
            }
            BuiltArtifact::Test(binary) => self.queue_tests(binary),
        }
    }

    /// Queues everything that still waits, so that no test depends on an artifact message.
    pub(super) fn finish(mut self, binaries: Vec<CompiledTestBinary>) {
        self.release_sd_tests();
        self.queue_lints();
        for binary in binaries {
            self.queue_tests(binary);
        }
        self.queue.close();
    }

    fn release_sd_tests(&mut self) {
        self.sd_is_built = true;
        for binary in std::mem::take(&mut self.waiting_for_sd) {
            self.queue_tests(binary);
        }
    }

    fn queue_lints(&mut self) {
        self.queue.push(CiTestLanes {
            gui_lane: Vec::new(),
            main_non_gui: Vec::new(),
            shared_aux: std::mem::take(&mut self.lints),
        });
    }

    fn queue_tests(&mut self, binary: CompiledTestBinary) {
        if self.queued.insert(binary.executable.clone()) {
            self.queue.push((self.plan)(&[binary]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BuiltArtifact, EarlyTests, Lane, LaneQueue};
    use crate::{plan_ci_test_lanes, CiTestLanes, CompiledTestBinary, TestInvocation};
    use std::path::PathBuf;

    fn binary(package: &str, target: &str, kind: &str) -> CompiledTestBinary {
        CompiledTestBinary {
            package_name: package.to_owned(),
            target_name: target.to_owned(),
            target_kinds: vec![kind.to_owned()],
            manifest_dir: PathBuf::from("repo"),
            executable: PathBuf::from(format!("{package}-{target}-{kind}.exe")),
        }
    }

    fn workspace() -> Vec<CompiledTestBinary> {
        vec![
            binary("git2", "integration", "test"),
            binary("soda-rs", "integration", "test"),
            binary("soda-rs", "soda_rs", "lib"),
            binary("soda-windows", "integration", "test"),
            binary("soda-windows", "soda_windows", "lib"),
            binary("xtask", "xtask", "bin"),
        ]
    }

    fn plan(binaries: &[CompiledTestBinary]) -> CiTestLanes {
        plan_ci_test_lanes(binaries, 6, 6, true)
    }

    fn lint() -> TestInvocation {
        TestInvocation {
            label: "soda-lints check".to_owned(),
            executable: PathBuf::from("soda-lints.exe"),
            manifest_dir: PathBuf::from("repo"),
            args: Vec::new(),
        }
    }

    /// Everything that has been queued, in the order that one lane would run it.
    fn queued(queue: &LaneQueue) -> Vec<String> {
        let mut queues = queue.lock();
        let queues = &mut *queues;
        [&mut queues.gui, &mut queues.main, &mut queues.shared_aux]
            .into_iter()
            .flat_map(|work| work.drain(..))
            .map(|invocation| format!("{} {}", invocation.label, invocation.args.join(" ")))
            .collect()
    }

    #[test]
    fn early_start_runs_the_same_work_as_the_whole_plan() {
        let binaries = workspace();
        let whole = LaneQueue::default();
        whole.push(plan(&binaries));
        let mut expected = queued(&whole);
        expected.push("soda-lints check ".to_owned());
        expected.sort();

        // Cargo can report artifacts in any order, more than once, or not at all.
        let reported = binaries.iter().rev().chain(&binaries).cloned();
        let programs = ["sd", "soda-lints", "sd", "soda-lints"];
        let programs = programs.map(|name| BuiltArtifact::Program(name.to_owned()));
        for artifacts in [
            Vec::new(),
            reported.clone().map(BuiltArtifact::Test).collect(),
            reported
                .map(BuiltArtifact::Test)
                .chain(programs)
                .collect::<Vec<_>>(),
        ] {
            let queue = LaneQueue::default();
            let mut early = EarlyTests::new(&queue, vec![lint()], plan);
            for artifact in artifacts {
                early.built(artifact);
            }
            early.finish(binaries.clone());
            let mut actual = queued(&queue);
            actual.sort();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn tests_that_start_sd_wait_for_the_new_sd() {
        let queue = LaneQueue::default();
        let mut early = EarlyTests::new(&queue, Vec::new(), plan);
        early.built(BuiltArtifact::Test(binary(
            "soda-windows",
            "soda_windows",
            "lib",
        )));
        early.built(BuiltArtifact::Test(binary(
            "soda-windows",
            "integration",
            "test",
        )));
        assert_eq!(
            queued(&queue),
            ["soda-windows (soda_windows) --test-threads 1"]
        );
        early.built(BuiltArtifact::Program("sd".to_owned()));
        assert_eq!(
            queued(&queue),
            ["soda-windows (integration) --test-threads 1"]
        );
    }

    #[test]
    fn a_lane_waits_for_work_until_the_queue_closes() {
        let queue = LaneQueue::default();
        std::thread::scope(|scope| {
            let lane = scope.spawn(|| {
                let first = queue.next(Lane::Main).map(|invocation| invocation.label);
                (first, queue.next(Lane::Main))
            });
            queue.push(plan(&[binary("git2", "integration", "test")]));
            queue.close();
            let (first, last) = lane.join().expect("lane thread");
            assert_eq!(first.as_deref(), Some("git2 (integration)"));
            assert_eq!(last, None);
        });
    }

    #[test]
    fn a_failed_build_drops_the_work_that_has_not_started() {
        let queue = LaneQueue::default();
        queue.push(plan(&workspace()));
        assert!(queue.next(Lane::Gui).is_some());
        queue.cancel();
        assert_eq!(queue.next(Lane::Gui), None);
        assert_eq!(queue.next(Lane::Main), None);
    }
}
