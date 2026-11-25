use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Mutex;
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
    pub command_path: Option<&'a Path>,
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
        Some(Component::Normal(name))
            if name == "objects" || name == "hooks" || name == "logs" =>
        {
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
    observed_at: Option<Instant>,
}

impl ReviewWatchDebouncer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: ReviewWatchEvent, observed_at: Instant) {
        match &mut self.pending {
            Some(pending) => {
                for path in event.paths {
                    if !pending.paths.contains(&path) {
                        pending.paths.push(path);
                    }
                }
            }
            None => {
                self.pending = Some(event);
            }
        }
        self.observed_at = Some(observed_at);
    }

    pub fn take_ready(&mut self, now: Instant) -> Option<ReviewWatchEvent> {
        let observed_at = self.observed_at?;
        if now.duration_since(observed_at) < REVIEW_WATCH_DEBOUNCE {
            return None;
        }
        self.observed_at = None;
        self.pending.take()
    }

    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.observed_at.map(|observed_at| {
            REVIEW_WATCH_DEBOUNCE.saturating_sub(now.duration_since(observed_at))
        })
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
    let mut handle = create_watcher()?;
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
    let mut handle = create_watcher()?;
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

fn create_watcher() -> Result<ReviewWatchHandle, ReviewWatchError> {
    let (sender, events) = mpsc::channel();
    let watcher = RecommendedWatcher::new(
        move |result: Result<notify::Event, notify::Error>| match result {
            Ok(event) => {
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
