//! Per-command timing capture for `-z`, `-Z`, and `sd dev perf on`.
//!
//! Recording is thread-local, so concurrent in-process commands never share a report. Each probe
//! is one thread-local read when capture is off.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

const REPORT_SCHEMA_VERSION: u8 = 1;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Phase {
    name: &'static str,
    start_ms: f64,
    duration_ms: f64,
    /// Time that no child phase explains. A large value shows where a probe is missing.
    self_ms: f64,
    depth: usize,
    count: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    name: &'static str,
    at_ms: f64,
    value: u64,
}

struct Recorder {
    started: Instant,
    depth: usize,
    phases: Vec<Phase>,
    events: Vec<Event>,
}

impl Recorder {
    fn new(started: Instant) -> Self {
        Self {
            started,
            depth: 0,
            phases: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Phases are stored parent first, so the nearest earlier phase one level up is the parent.
    fn assign_self_times(&mut self) {
        let mut parents: Vec<usize> = Vec::new();
        for index in 0..self.phases.len() {
            let duration = self.phases[index].duration_ms;
            self.phases[index].self_ms = duration;
            parents.truncate(self.phases[index].depth);
            if let Some(parent) = parents.last() {
                self.phases[*parent].self_ms -= duration;
            }
            parents.push(index);
        }
        for phase in &mut self.phases {
            // Keep the microsecond precision of `millis` after the subtractions.
            phase.self_ms = (phase.self_ms.max(0.0) * 1_000.0).round() / 1_000.0;
        }
    }

    fn elapsed_ms(&self) -> f64 {
        millis(self.started.elapsed().as_nanos())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    schema_version: u8,
    cli_version: &'a str,
    command: &'a str,
    started_at_epoch_ms: u64,
    duration_ms: f64,
    exit_code: u8,
    phases: &'a [Phase],
    events: &'a [Event],
}

thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
}

fn millis(nanos: u128) -> f64 {
    (nanos / 1_000) as f64 / 1_000.0
}

/// Times one block. The phase closes when the value is dropped, including on early return.
#[must_use = "a dropped span ends its phase"]
pub(crate) struct Span {
    index: Option<usize>,
    started: Instant,
}

pub(crate) fn span(name: &'static str) -> Span {
    open(name, false)
}

/// Times one iteration of a loop. Samples with the same name and parent share one phase with a
/// `count`, so a command over thousands of files still writes a short report.
pub(crate) fn sample(name: &'static str) -> Span {
    open(name, true)
}

fn open(name: &'static str, aggregate: bool) -> Span {
    let index = RECORDER.with_borrow_mut(|recorder| {
        let recorder = recorder.as_mut()?;
        let depth = recorder.depth;
        recorder.depth += 1;
        if aggregate {
            // A phase at a lower depth is the parent. Samples do not merge across parents.
            let shared = recorder
                .phases
                .iter()
                .enumerate()
                .rev()
                .take_while(|(_, phase)| phase.depth >= depth)
                .find(|(_, phase)| phase.name == name && phase.depth == depth)
                .map(|(index, _)| index);
            if let Some(index) = shared {
                recorder.phases[index].count += 1;
                return Some(index);
            }
        }
        let start_ms = recorder.elapsed_ms();
        recorder.phases.push(Phase {
            name,
            start_ms,
            duration_ms: 0.0,
            self_ms: 0.0,
            depth,
            count: 1,
        });
        Some(recorder.phases.len() - 1)
    });
    Span {
        index,
        started: Instant::now(),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(index) = self.index else {
            return;
        };
        let elapsed = millis(self.started.elapsed().as_nanos());
        RECORDER.with_borrow_mut(|recorder| {
            if let Some(recorder) = recorder.as_mut() {
                recorder.depth = recorder.depth.saturating_sub(1);
                if let Some(phase) = recorder.phases.get_mut(index) {
                    phase.duration_ms += elapsed;
                }
            }
        });
    }
}

/// Times consecutive steps of one function. Each `next` closes the prior step.
pub(crate) struct Steps(Option<Span>);

impl Steps {
    pub(crate) fn start(name: &'static str) -> Self {
        Self(Some(span(name)))
    }

    pub(crate) fn next(&mut self, name: &'static str) {
        // Close the prior step before the new one opens, so both keep the same depth.
        self.0 = None;
        self.0 = Some(span(name));
    }
}

/// Records a workload size, such as the number of submitted files.
pub(crate) fn event(name: &'static str, value: usize) {
    RECORDER.with_borrow_mut(|recorder| {
        if let Some(recorder) = recorder.as_mut() {
            let at_ms = recorder.elapsed_ms();
            recorder.events.push(Event {
                name,
                at_ms,
                value: value as u64,
            });
        }
    });
}

/// `sidequest ... -z` selects sparse paths, so only `-Z` requests capture after that command.
pub(crate) fn is_capture_flag(argument: &str, command: Option<&str>) -> bool {
    argument == "-Z" || (argument == "-z" && command != Some("sidequest"))
}

/// Reports whether the raw arguments ask for capture.
pub(crate) fn requested(args: &[String]) -> bool {
    let mut command = None;
    let mut index = 0;
    while index < args.len() && args[index] == "-g" {
        index += 2;
    }
    for argument in args
        .iter()
        .skip(index)
        .take_while(|argument| *argument != "--")
    {
        if is_capture_flag(argument, command) {
            return true;
        }
        command = command.or(Some(argument.as_str()));
    }
    false
}

/// Finds the shared `.sd` directory for a path inside a primary or linked worktree. This reads a
/// few paths only, because the sticky check runs for every command.
fn workspace_root(directory: &Path) -> Option<PathBuf> {
    for ancestor in directory.ancestors() {
        let marker = ancestor.join(".git");
        let Ok(metadata) = fs::metadata(&marker) else {
            continue;
        };
        if metadata.is_dir() {
            return Some(ancestor.join(".sd"));
        }
        let pointer = fs::read_to_string(&marker).ok()?;
        let private_dir = ancestor.join(pointer.trim().strip_prefix("gitdir:")?.trim());
        let common = fs::read_to_string(private_dir.join("commondir")).ok()?;
        let common = fs::canonicalize(private_dir.join(common.trim())).ok()?;
        return Some(common.parent()?.join(".sd"));
    }
    None
}

pub(crate) fn marker_path(repo_root: &Path) -> PathBuf {
    workspace_root(repo_root)
        .unwrap_or_else(|| repo_root.join(".sd"))
        .join("dev")
        .join("perf.json")
}

pub(crate) fn marker_enabled(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| value.get("enabled")?.as_bool())
        == Some(true)
}

/// Owns the recording for one command and restores any outer recording.
pub(crate) struct Capture {
    started: Instant,
    started_at_epoch_ms: u64,
    outer: Option<Recorder>,
}

impl Capture {
    pub(crate) fn start(requested: bool, repo_root: &Path, started: Instant) -> Option<Self> {
        if !requested && !marker_enabled(&marker_path(repo_root)) {
            return None;
        }
        let started_at_epoch_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        let mut recorder = Recorder::new(started);
        // Parsing ends before the capture request is known, so this phase is added here.
        recorder.phases.push(Phase {
            name: "runtime:parse-args",
            start_ms: 0.0,
            duration_ms: recorder.elapsed_ms(),
            self_ms: 0.0,
            depth: 0,
            count: 1,
        });
        Some(Self {
            started,
            started_at_epoch_ms,
            outer: RECORDER.replace(Some(recorder)),
        })
    }

    /// Writes the report and returns the line for stderr. A capture failure never changes the
    /// command result.
    pub(crate) fn finish(mut self, repo_root: &Path, command: &str, exit_code: u8) -> String {
        let duration_ms = millis(self.started.elapsed().as_nanos());
        let Some(mut recorder) = RECORDER.replace(self.outer.take()) else {
            return "soda: performance report not written: capture was lost\n".to_owned();
        };
        recorder.assign_self_times();
        // `clone`, `uninit`, and commands outside a repository have no `.sd` at this point. The
        // report goes to the temporary directory so that every command can be measured.
        let directory = workspace_root(repo_root)
            .filter(|root| root.is_dir())
            .map_or_else(
                || std::env::temp_dir().join("soda-perf"),
                |root| root.join("perf"),
            );
        let report = Report {
            schema_version: REPORT_SCHEMA_VERSION,
            cli_version: crate::VERSION,
            command,
            started_at_epoch_ms: self.started_at_epoch_ms,
            duration_ms,
            exit_code,
            phases: &recorder.phases,
            events: &recorder.events,
        };
        match write_report(&directory, &report) {
            Ok(path) => format!("{}\n", path.display()),
            Err(error) => format!("soda: performance report not written: {error}\n"),
        }
    }
}

fn write_report(directory: &Path, report: &Report<'_>) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let command = report
        .command
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect::<String>();
    // The time comes first because `sd doctor` keeps the newest reports by file name.
    let path = directory.join(format!(
        "{:013}-{command}-{}.json",
        report.started_at_epoch_ms,
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&path, serde_json::to_vec_pretty(report)?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::{requested, sample, span, Recorder, RECORDER};
    use std::time::Instant;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn capture_flag_is_distinct_from_sidequest_sparse_paths() {
        assert!(requested(&args(&["-z", "status"])));
        assert!(requested(&args(&["-g", "user.name=x", "-z", "status"])));
        assert!(requested(&args(&["submit", "-d", "text", "-z"])));
        assert!(requested(&args(&["sidequest", "start", "name", "-Z"])));
        assert!(!requested(&args(&[
            "sidequest",
            "start",
            "name",
            "-z",
            "src"
        ])));
        assert!(!requested(&args(&["submit", "--", "-z"])));
    }

    #[test]
    fn self_time_excludes_child_phases() {
        let mut recorder = Recorder::new(Instant::now());
        for (name, depth, duration_ms) in [
            ("root", 0, 10.0),
            ("first", 1, 6.0),
            ("leaf", 2, 5.5),
            ("second", 1, 3.0),
            ("other", 0, 2.0),
        ] {
            recorder.phases.push(super::Phase {
                name,
                start_ms: 0.0,
                duration_ms,
                self_ms: 0.0,
                depth,
                count: 1,
            });
        }
        recorder.assign_self_times();
        let times = recorder
            .phases
            .iter()
            .map(|phase| (phase.name, phase.self_ms))
            .collect::<Vec<_>>();
        assert_eq!(
            times,
            vec![
                ("root", 1.0),
                ("first", 0.5),
                ("leaf", 5.5),
                ("second", 3.0),
                ("other", 2.0)
            ]
        );
    }

    #[test]
    fn samples_share_one_phase_per_parent() {
        let outer = RECORDER.replace(Some(Recorder::new(Instant::now())));
        for parent in ["first", "second"] {
            let _parent = span(parent);
            for _ in 0..3 {
                let _file = sample("file");
            }
        }
        let recorded = RECORDER.replace(outer).map(|recorder| {
            recorder
                .phases
                .iter()
                .map(|phase| (phase.name, phase.depth, phase.count))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            recorded,
            Some(vec![
                ("first", 0, 1),
                ("file", 1, 3),
                ("second", 0, 1),
                ("file", 1, 3)
            ])
        );
    }
}
