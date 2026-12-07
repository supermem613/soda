use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewLiveMode {
    Off,
    On,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewLiveState {
    Idle,
    Live,
    Refreshing,
    Stale,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewLiveSnapshot {
    pub mode: ReviewLiveMode,
    pub state: ReviewLiveState,
    pub generation: u64,
    pub last_success_at: Option<u64>,
    pub error: Option<String>,
}

pub struct ReviewLiveSession {
    snapshot: ReviewLiveSnapshot,
    subscribers: Vec<Sender<ReviewLiveSnapshot>>,
}

impl ReviewLiveSession {
    pub fn new() -> Self {
        Self {
            snapshot: ReviewLiveSnapshot {
                mode: ReviewLiveMode::Off,
                state: ReviewLiveState::Idle,
                generation: 0,
                last_success_at: None,
                error: None,
            },
            subscribers: Vec::new(),
        }
    }

    pub fn snapshot(&self) -> ReviewLiveSnapshot {
        self.snapshot.clone()
    }

    pub fn subscribe(&mut self) -> Receiver<ReviewLiveSnapshot> {
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(self.snapshot.clone());
        self.subscribers.push(sender);
        receiver
    }

    pub fn set_enabled(&mut self, enabled: bool) -> ReviewLiveSnapshot {
        self.snapshot.mode = if enabled {
            ReviewLiveMode::On
        } else {
            ReviewLiveMode::Off
        };
        if enabled {
            if matches!(
                self.snapshot.state,
                ReviewLiveState::Idle | ReviewLiveState::Error | ReviewLiveState::Stale
            ) {
                self.snapshot.state = ReviewLiveState::Live;
                self.snapshot.error = None;
            }
        } else {
            self.snapshot.state = ReviewLiveState::Idle;
            self.snapshot.error = None;
        }
        self.publish()
    }

    pub fn begin_refresh(&mut self) -> ReviewLiveSnapshot {
        self.snapshot.state = ReviewLiveState::Refreshing;
        self.snapshot.error = None;
        self.publish()
    }

    pub fn end_refresh_ok(&mut self, at: u64) -> ReviewLiveSnapshot {
        self.snapshot.generation += 1;
        self.snapshot.last_success_at = Some(at);
        self.snapshot.error = None;
        self.snapshot.state = if self.snapshot.mode == ReviewLiveMode::On {
            ReviewLiveState::Live
        } else {
            ReviewLiveState::Idle
        };
        self.publish()
    }

    pub fn end_refresh_error(&mut self, message: impl Into<String>) -> ReviewLiveSnapshot {
        self.snapshot.state = ReviewLiveState::Error;
        self.snapshot.error = Some(message.into());
        self.publish()
    }

    pub fn mark_stale(&mut self, message: impl Into<String>) -> ReviewLiveSnapshot {
        self.snapshot.state = ReviewLiveState::Stale;
        self.snapshot.error = Some(message.into());
        self.publish()
    }

    fn publish(&self) -> ReviewLiveSnapshot {
        for subscriber in &self.subscribers {
            let _ = subscriber.send(self.snapshot.clone());
        }
        self.snapshot.clone()
    }
}

impl Default for ReviewLiveSession {
    fn default() -> Self {
        Self::new()
    }
}

pub const REVIEW_WATCH_DEBOUNCE: Duration = Duration::from_millis(150);
// Measured interactive save bursts settle within 150 ms while continuous build/test
// writers emit events every ~50 ms; 1000 ms bounds starvation without breaking burst coalescing.
pub const REVIEW_WATCH_MAX_BATCH_AGE: Duration = Duration::from_millis(1000);
// Single edits touch a handful of files while repo-wide checkout/build bursts can emit
// thousands; 256 caps per-batch memory and flushes large bursts promptly.
pub const REVIEW_WATCH_MAX_BATCH_PATHS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeLiveWatchKind {
    Ignore,
    Navigate,
    Refresh,
}

pub struct NativeLiveWatchContext<'a> {
    pub repo_root: &'a Path,
    pub git_dir: Option<&'a Path>,
    pub common_git_dir: Option<&'a Path>,
    pub pending_path: Option<&'a Path>,
    pub command_path: Option<&'a Path>,
}

fn strip_windows_verbatim_prefix(path: &Path) -> &Path {
    if !cfg!(windows) {
        return path;
    }
    path.to_str()
        .and_then(|raw| raw.strip_prefix(r"\\?\"))
        .map(Path::new)
        .unwrap_or(path)
}

fn os_eq(left: &std::ffi::OsStr, right: &std::ffi::OsStr) -> bool {
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

fn paths_match(left: &Path, right: &Path) -> bool {
    let left = strip_windows_verbatim_prefix(left);
    let right = strip_windows_verbatim_prefix(right);
    let mut left_components = left.components();
    let mut right_components = right.components();
    loop {
        match (left_components.next(), right_components.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) => {
                if !os_eq(a.as_os_str(), b.as_os_str()) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// Returns true when `path` is the authoritative worktree `pending.json` file or
/// an atomic replacement sibling (`pending.json.tmp.*`) in the same directory.
pub fn is_pending_metadata_path(path: &Path, pending_path: &Path) -> bool {
    let (Some(parent), Some(pending_parent)) = (path.parent(), pending_path.parent()) else {
        return false;
    };
    if !paths_match(parent, pending_parent) {
        return false;
    }
    let (Some(name), Some(pending_name)) = (path.file_name(), pending_path.file_name()) else {
        return false;
    };
    if os_eq(name, pending_name) {
        return true;
    }
    let name = name.to_string_lossy();
    let temp_prefix = format!("{}.tmp.", pending_name.to_string_lossy());
    let name_bytes = name.as_bytes();
    let prefix_bytes = temp_prefix.as_bytes();
    if name_bytes.len() <= prefix_bytes.len() {
        return false;
    }
    if cfg!(windows) {
        name_bytes[..prefix_bytes.len()].eq_ignore_ascii_case(prefix_bytes)
    } else {
        name_bytes.starts_with(prefix_bytes)
    }
}

pub fn classify_native_live_watch_path(
    path: &Path,
    context: &NativeLiveWatchContext<'_>,
) -> NativeLiveWatchKind {
    // Navigate is this session's runtime command path. Basename matching would
    // treat a worktree file named command.json as navigation.
    if context.command_path.is_some_and(|command| path == command) {
        return NativeLiveWatchKind::Navigate;
    }
    if context
        .pending_path
        .is_some_and(|pending| is_pending_metadata_path(path, pending))
    {
        return NativeLiveWatchKind::Refresh;
    }
    if let Some(refresh) = git_identity_event(path, context.git_dir)
        .or_else(|| git_identity_event(path, context.common_git_dir))
    {
        return if refresh {
            NativeLiveWatchKind::Refresh
        } else {
            NativeLiveWatchKind::Ignore
        };
    }
    soda_or_worktree_event(path, context.repo_root)
}

fn git_identity_event(path: &Path, git_dir: Option<&Path>) -> Option<bool> {
    let relative = path.strip_prefix(git_dir?).ok()?;
    match relative.components().next() {
        Some(Component::Normal(name)) if name == "objects" || name == "hooks" || name == "logs" => {
            Some(false)
        }
        Some(_) | None => Some(true),
    }
}

fn soda_or_worktree_event(path: &Path, repo_root: &Path) -> NativeLiveWatchKind {
    let Ok(relative) = path.strip_prefix(repo_root) else {
        return NativeLiveWatchKind::Ignore;
    };
    let mut components = relative.components();
    match components.next() {
        Some(Component::Normal(name)) if name == ".sd" => match components.next() {
            Some(Component::Normal(name))
                if name == "review" || name == "locks" || name == "journal" =>
            {
                NativeLiveWatchKind::Ignore
            }
            Some(Component::Normal(name)) if name == "worktrees" => {
                // Existing container metadata is not pending-file content.
                // Missing containers still refresh so removal is observable.
                if components.count() <= 1 && path.is_dir() {
                    NativeLiveWatchKind::Ignore
                } else {
                    NativeLiveWatchKind::Refresh
                }
            }
            Some(_) => NativeLiveWatchKind::Refresh,
            None => NativeLiveWatchKind::Ignore,
        },
        Some(_) => NativeLiveWatchKind::Refresh,
        None => NativeLiveWatchKind::Ignore,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewWatchEvent {
    pub paths: Vec<PathBuf>,
}

#[derive(Default)]
pub struct ReviewWatchDebouncer {
    pending: Option<ReviewWatchEvent>,
    first_observed_at: Option<Instant>,
    observed_at: Option<Instant>,
}

impl ReviewWatchDebouncer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: ReviewWatchEvent, observed_at: Instant) {
        if event.paths.is_empty() {
            return;
        }
        let pending = self
            .pending
            .get_or_insert_with(|| ReviewWatchEvent { paths: Vec::new() });
        for path in event.paths {
            if pending.paths.len() >= REVIEW_WATCH_MAX_BATCH_PATHS {
                break;
            }
            if !pending.paths.contains(&path) {
                pending.paths.push(path);
            }
        }
        self.first_observed_at.get_or_insert(observed_at);
        self.observed_at = Some(observed_at);
    }

    pub fn take_ready(&mut self, now: Instant) -> Option<ReviewWatchEvent> {
        let observed_at = self.observed_at?;
        let first_observed_at = self.first_observed_at.unwrap_or(observed_at);
        let at_path_cap = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.paths.len() >= REVIEW_WATCH_MAX_BATCH_PATHS);
        let quiet_ready = now.duration_since(observed_at) >= REVIEW_WATCH_DEBOUNCE;
        let max_age_ready = now.duration_since(first_observed_at) >= REVIEW_WATCH_MAX_BATCH_AGE;
        if !at_path_cap && !quiet_ready && !max_age_ready {
            return None;
        }
        self.first_observed_at = None;
        self.observed_at = None;
        self.pending.take()
    }

    fn remaining(&self, now: Instant) -> Option<Duration> {
        let observed_at = self.observed_at?;
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.paths.len() >= REVIEW_WATCH_MAX_BATCH_PATHS)
        {
            return Some(Duration::ZERO);
        }
        let first_observed_at = self.first_observed_at.unwrap_or(observed_at);
        let quiet_remaining = REVIEW_WATCH_DEBOUNCE.saturating_sub(now.duration_since(observed_at));
        let age_remaining =
            REVIEW_WATCH_MAX_BATCH_AGE.saturating_sub(now.duration_since(first_observed_at));
        Some(quiet_remaining.min(age_remaining))
    }
}

#[derive(Debug)]
pub enum ReviewWatchError {
    Notify(notify::Error),
}

impl fmt::Display for ReviewWatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Notify(error) => write!(formatter, "review watch failed: {error}"),
        }
    }
}

impl std::error::Error for ReviewWatchError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewWatchSetupError {
    pub root: PathBuf,
    pub error: String,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ReviewWatchReceiveError {
    Timeout,
    Closed,
    Notify(String),
    DebouncerPoisoned,
}

pub struct ReviewWatchHandle {
    watcher: RecommendedWatcher,
    events: Receiver<Result<ReviewWatchEvent, String>>,
    setup_errors: Vec<ReviewWatchSetupError>,
    debouncer: Mutex<ReviewWatchDebouncer>,
    closed: AtomicBool,
}

pub fn watch_review_path(path: impl AsRef<Path>) -> Result<ReviewWatchHandle, ReviewWatchError> {
    let mut handle = create_watcher(None)?;
    handle
        .watcher
        .watch(path.as_ref(), RecursiveMode::Recursive)
        .map_err(ReviewWatchError::Notify)?;
    Ok(handle)
}

pub fn watch_review_paths<I, P>(paths: I) -> Result<ReviewWatchHandle, ReviewWatchError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    watch_review_paths_with_optional_filter(paths, None)
}

/// Watches `paths` recursively while dropping ignored paths before the debouncer so
/// background `.git/objects`, `.sd/locks`, or `.sd/journal` chatter never resets debounce.
pub fn watch_review_paths_filtered<I, P, F>(
    paths: I,
    filter: F,
) -> Result<ReviewWatchHandle, ReviewWatchError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
    F: Fn(&Path) -> bool + Send + Sync + 'static,
{
    watch_review_paths_with_optional_filter(paths, Some(Arc::new(filter)))
}

type PathFilter = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

fn watch_review_paths_with_optional_filter<I, P>(
    paths: I,
    filter: Option<PathFilter>,
) -> Result<ReviewWatchHandle, ReviewWatchError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut handle = create_watcher(filter)?;
    for path in paths {
        let root = path.as_ref().to_path_buf();
        if let Err(error) = handle.watcher.watch(&root, RecursiveMode::Recursive) {
            handle.setup_errors.push(ReviewWatchSetupError {
                root,
                error: error.to_string(),
            });
        }
    }
    Ok(handle)
}

fn create_watcher(filter: Option<PathFilter>) -> Result<ReviewWatchHandle, ReviewWatchError> {
    let (sender, events) = mpsc::channel();
    let watcher = RecommendedWatcher::new(
        move |result: Result<notify::Event, notify::Error>| match result {
            Ok(mut event) => {
                if let Some(filter) = filter.as_ref() {
                    event.paths.retain(|path| filter(path));
                    if event.paths.is_empty() {
                        return;
                    }
                }
                let _ = sender.send(Ok(ReviewWatchEvent { paths: event.paths }));
            }
            Err(error) => {
                let _ = sender.send(Err(error.to_string()));
            }
        },
        Config::default(),
    )
    .map_err(ReviewWatchError::Notify)?;
    Ok(ReviewWatchHandle {
        watcher,
        events,
        setup_errors: Vec::new(),
        debouncer: Mutex::new(ReviewWatchDebouncer::new()),
        closed: AtomicBool::new(false),
    })
}

impl ReviewWatchHandle {
    pub fn setup_errors(&self) -> &[ReviewWatchSetupError] {
        &self.setup_errors
    }

    pub fn poll_ready(&self) -> Result<Option<ReviewWatchEvent>, ReviewWatchReceiveError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ReviewWatchReceiveError::Closed);
        }
        loop {
            match self.events.try_recv() {
                Ok(Ok(event)) => {
                    self.debouncer
                        .lock()
                        .map_err(|_| ReviewWatchReceiveError::DebouncerPoisoned)?
                        .push(event, Instant::now());
                }
                Ok(Err(message)) => return Err(ReviewWatchReceiveError::Notify(message)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Err(ReviewWatchReceiveError::Closed);
                }
            }
        }
        Ok(self
            .debouncer
            .lock()
            .map_err(|_| ReviewWatchReceiveError::DebouncerPoisoned)?
            .take_ready(Instant::now()))
    }

    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<ReviewWatchEvent, ReviewWatchReceiveError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ReviewWatchReceiveError::Closed);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            {
                let mut debouncer = self
                    .debouncer
                    .lock()
                    .map_err(|_| ReviewWatchReceiveError::DebouncerPoisoned)?;
                if let Some(event) = debouncer.take_ready(now) {
                    return Ok(event);
                }
            }

            let remaining = deadline.saturating_duration_since(now);
            if remaining.is_zero() {
                return Err(ReviewWatchReceiveError::Timeout);
            }
            let quiet_remaining = self
                .debouncer
                .lock()
                .map_err(|_| ReviewWatchReceiveError::DebouncerPoisoned)?
                .remaining(now);
            let wait = quiet_remaining.map_or(remaining, |quiet| quiet.min(remaining));
            match self.events.recv_timeout(wait) {
                Ok(Ok(event)) => {
                    self.debouncer
                        .lock()
                        .map_err(|_| ReviewWatchReceiveError::DebouncerPoisoned)?
                        .push(event, Instant::now());
                }
                Ok(Err(message)) => return Err(ReviewWatchReceiveError::Notify(message)),
                Err(RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline
                        && self
                            .debouncer
                            .lock()
                            .map_err(|_| ReviewWatchReceiveError::DebouncerPoisoned)?
                            .remaining(Instant::now())
                            .is_some()
                    {
                        return Err(ReviewWatchReceiveError::Timeout);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Err(ReviewWatchReceiveError::Closed),
            }
        }
    }

    pub fn close(&mut self) -> Result<(), ReviewWatchError> {
        self.closed.store(true, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;

    #[test]
    fn debouncer_flushes_under_continuous_writes_at_max_batch_age() {
        let mut debouncer = ReviewWatchDebouncer::new();
        let start = Instant::now();
        let mut flushed = None;
        for step in 0..30 {
            let now = start + Duration::from_millis(step * 50);
            debouncer.push(
                ReviewWatchEvent {
                    paths: vec![PathBuf::from(format!("file-{step}.txt"))],
                },
                now,
            );
            if let Some(batch) = debouncer.take_ready(now) {
                flushed = Some((now.duration_since(start), batch));
                break;
            }
        }
        let (elapsed, batch) = flushed.required("continuous writes must flush at max batch age");
        assert!(
            elapsed <= Duration::from_millis(1100),
            "batch must flush within max age, got {elapsed:?}"
        );
        assert!(!batch.paths.is_empty());
    }

    #[test]
    fn debouncer_caps_batch_size_on_large_burst() {
        let mut debouncer = ReviewWatchDebouncer::new();
        let now = Instant::now();
        for index in 0..300 {
            debouncer.push(
                ReviewWatchEvent {
                    paths: vec![PathBuf::from(format!("burst-{index}.txt"))],
                },
                now,
            );
        }
        let batch = debouncer
            .take_ready(now)
            .required("burst exceeding max batch size must flush immediately");
        assert!(
            batch.paths.len() <= 256,
            "batch path count must stay bounded, got {}",
            batch.paths.len()
        );
    }

    #[test]
    fn debouncer_ignores_empty_events_without_resetting_quiet_window() {
        let mut debouncer = ReviewWatchDebouncer::new();
        let start = Instant::now();
        debouncer.push(
            ReviewWatchEvent {
                paths: vec![PathBuf::from("tracked.rs")],
            },
            start,
        );
        debouncer.push(
            ReviewWatchEvent { paths: Vec::new() },
            start + Duration::from_millis(120),
        );
        let ready = debouncer
            .take_ready(start + REVIEW_WATCH_DEBOUNCE)
            .required("empty filtered event must not reset quiet window");
        assert_eq!(ready.paths, vec![PathBuf::from("tracked.rs")]);
    }

    #[test]
    fn pending_metadata_watch_matches_authoritative_file_and_atomic_siblings() {
        let repo_root = Path::new("worktree-root");
        let pending_path = Path::new("shared-sd")
            .join("worktrees")
            .join("sidequest-a")
            .join("pending.json");
        let temp_sibling = Path::new("shared-sd")
            .join("worktrees")
            .join("sidequest-a")
            .join("pending.json.tmp.1796662385.1");
        let other_worktree = Path::new("shared-sd")
            .join("worktrees")
            .join("sidequest-b")
            .join("pending.json");
        let lock_file = Path::new("shared-sd").join("locks").join("pending.lock");

        assert!(is_pending_metadata_path(&pending_path, &pending_path));
        assert!(is_pending_metadata_path(&temp_sibling, &pending_path));
        assert!(!is_pending_metadata_path(&other_worktree, &pending_path));
        assert!(!is_pending_metadata_path(&lock_file, &pending_path));

        let context = NativeLiveWatchContext {
            repo_root,
            git_dir: None,
            common_git_dir: None,
            pending_path: Some(&pending_path),
            command_path: None,
        };
        assert_eq!(
            classify_native_live_watch_path(&pending_path, &context),
            NativeLiveWatchKind::Refresh
        );
        assert_eq!(
            classify_native_live_watch_path(&temp_sibling, &context),
            NativeLiveWatchKind::Refresh
        );
        assert_eq!(
            classify_native_live_watch_path(&other_worktree, &context),
            NativeLiveWatchKind::Ignore
        );
    }
}
