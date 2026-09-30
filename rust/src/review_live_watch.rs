use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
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
}

pub struct ReviewWatchHandle {
    watcher: Option<RecommendedWatcher>,
    events: Receiver<Result<ReviewWatchEvent, String>>,
    setup_errors: Vec<ReviewWatchSetupError>,
    debouncer: Mutex<ReviewWatchDebouncer>,
}

pub fn watch_review_path(path: impl AsRef<Path>) -> Result<ReviewWatchHandle, ReviewWatchError> {
    let mut handle = create_watcher()?;
    handle
        .watcher
        .as_mut()
        .expect("new review watcher should be available")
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
        if let Err(error) = handle
            .watcher
            .as_mut()
            .expect("new review watcher should be available")
            .watch(&root, RecursiveMode::Recursive)
        {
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
        watcher: Some(watcher),
        events,
        setup_errors: Vec::new(),
        debouncer: Mutex::new(ReviewWatchDebouncer::new()),
    })
}

impl ReviewWatchHandle {
    pub fn setup_errors(&self) -> &[ReviewWatchSetupError] {
        &self.setup_errors
    }

    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<ReviewWatchEvent, ReviewWatchReceiveError> {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            {
                let mut debouncer = self
                    .debouncer
                    .lock()
                    .expect("review watch debouncer mutex should not be poisoned");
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
                .expect("review watch debouncer mutex should not be poisoned")
                .remaining(now);
            let wait = quiet_remaining.map_or(remaining, |quiet| quiet.min(remaining));
            match self.events.recv_timeout(wait) {
                Ok(Ok(event)) => {
                    self.debouncer
                        .lock()
                        .expect("review watch debouncer mutex should not be poisoned")
                        .push(event, Instant::now());
                }
                Ok(Err(message)) => return Err(ReviewWatchReceiveError::Notify(message)),
                Err(RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline
                        && self
                            .debouncer
                            .lock()
                            .expect("review watch debouncer mutex should not be poisoned")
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
        self.watcher.take();
        Ok(())
    }
}
