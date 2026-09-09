use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const LOCK_STALE_MS: u64 = 30_000;
pub const SUBMIT_LOCK_STALE_MS: u64 = 120_000;
pub const LOCK_ACQUISITION_RETRIES: u32 = 50;
pub const LOCK_RETRY_BACKOFF_FACTOR: f64 = 1.2;
pub const LOCK_RETRY_MIN_MS: u64 = 20;
pub const LOCK_RETRY_MAX_MS: u64 = 200;

const OWNER_FILE: &str = "owner";
const HEARTBEAT_FILE: &str = "heartbeat";
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq)]
pub struct LockOptions {
    pub stale_after: Duration,
    pub max_retries: u32,
    pub retry_backoff_factor: f64,
    pub retry_backoff_min: Duration,
    pub retry_backoff_max: Duration,
    pub heartbeat_interval: Option<Duration>,
}

impl Default for LockOptions {
    fn default() -> Self {
        Self {
            stale_after: Duration::from_millis(LOCK_STALE_MS),
            max_retries: LOCK_ACQUISITION_RETRIES,
            retry_backoff_factor: LOCK_RETRY_BACKOFF_FACTOR,
            retry_backoff_min: Duration::from_millis(LOCK_RETRY_MIN_MS),
            retry_backoff_max: Duration::from_millis(LOCK_RETRY_MAX_MS),
            heartbeat_interval: None,
        }
    }
}

impl LockOptions {
    pub fn submit() -> Self {
        Self {
            stale_after: Duration::from_millis(SUBMIT_LOCK_STALE_MS),
            ..Self::default()
        }
    }

    pub fn with_stale_after(mut self, stale_after: Duration) -> Self {
        self.stale_after = stale_after;
        self
    }

    pub fn with_stale_window(self, stale_after: Duration) -> Self {
        self.with_stale_after(stale_after)
    }

    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn with_retry_backoff(mut self, factor: f64, minimum: Duration, maximum: Duration) -> Self {
        self.retry_backoff_factor = factor;
        self.retry_backoff_min = minimum;
        self.retry_backoff_max = maximum;
        self
    }

    pub fn with_heartbeat_interval(mut self, heartbeat_interval: Duration) -> Self {
        self.heartbeat_interval = Some(heartbeat_interval);
        self
    }

    fn validate(&self) -> Result<(), LockError> {
        if self.stale_after.is_zero() {
            return Err(LockError::InvalidOptions {
                reason: "stale window must be positive".to_owned(),
            });
        }
        if self.retry_backoff_min > self.retry_backoff_max {
            return Err(LockError::InvalidOptions {
                reason: "minimum retry backoff exceeds maximum".to_owned(),
            });
        }
        if !self.retry_backoff_factor.is_finite() || self.retry_backoff_factor < 1.0 {
            return Err(LockError::InvalidOptions {
                reason: "retry backoff factor must be finite and at least one".to_owned(),
            });
        }
        if self
            .heartbeat_interval
            .is_some_and(|interval| interval.is_zero())
        {
            return Err(LockError::InvalidOptions {
                reason: "heartbeat interval must be positive".to_owned(),
            });
        }
        Ok(())
    }

    fn heartbeat_interval(&self) -> Duration {
        self.heartbeat_interval.unwrap_or_else(|| {
            let interval = self.stale_after / 3;
            if interval.is_zero() {
                Duration::from_millis(1)
            } else {
                interval
            }
        })
    }
}

impl From<&LockOptions> for LockOptions {
    fn from(options: &LockOptions) -> Self {
        options.clone()
    }
}

#[derive(Debug)]
pub enum LockError {
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    Contended {
        lock_dir: PathBuf,
    },
    InvalidOptions {
        reason: String,
    },
    Compromised {
        lock_dir: PathBuf,
        reason: String,
    },
}

impl fmt::Display for LockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io {
                operation,
                path,
                source,
            } => write!(
                formatter,
                "could not {operation} {}: {source}",
                path.display()
            ),
            Self::Contended { lock_dir } => {
                write!(formatter, "lock is held at {}", lock_dir.display())
            }
            Self::InvalidOptions { reason } => write!(formatter, "invalid lock options: {reason}"),
            Self::Compromised { lock_dir, reason } => {
                write!(
                    formatter,
                    "lock compromised at {}: {reason}",
                    lock_dir.display()
                )
            }
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum LockReleaseError {
    AlreadyReleased {
        lock_dir: PathBuf,
    },
    Compromised {
        lock_dir: PathBuf,
        reason: String,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl LockReleaseError {
    pub fn is_expected(&self) -> bool {
        matches!(
            self,
            Self::AlreadyReleased { .. } | Self::Compromised { .. }
        )
    }
}

impl fmt::Display for LockReleaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyReleased { lock_dir } => {
                write!(
                    formatter,
                    "lock was already released at {}",
                    lock_dir.display()
                )
            }
            Self::Compromised { lock_dir, reason } => {
                write!(
                    formatter,
                    "lock compromised at {}: {reason}",
                    lock_dir.display()
                )
            }
            Self::Io {
                operation,
                path,
                source,
            } => write!(
                formatter,
                "could not {operation} {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for LockReleaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum GuardedError<E> {
    Acquire(LockError),
    Release(LockReleaseError),
    Operation(E),
    Compromised(LockError),
}

impl<E: fmt::Display> fmt::Display for GuardedError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Acquire(error) => error.fmt(formatter),
            Self::Release(error) => error.fmt(formatter),
            Self::Operation(error) => write!(formatter, "guarded operation failed: {error}"),
            Self::Compromised(error) => error.fmt(formatter),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for GuardedError<E> {}

#[derive(Debug)]
pub struct LockGuard {
    lock_dir: PathBuf,
    lease_dir: PathBuf,
    owner_token: String,
    stale_after: Duration,
    stop_sender: Option<Sender<()>>,
    compromised: Arc<AtomicBool>,
    heartbeat_thread: Option<JoinHandle<()>>,
    released: bool,
}

impl LockGuard {
    pub fn acquire(lock_dir: impl AsRef<Path>) -> Result<Self, LockError> {
        Self::acquire_with_options(lock_dir, LockOptions::default())
    }

    pub fn acquire_with_options(
        lock_dir: impl AsRef<Path>,
        options: impl Into<LockOptions>,
    ) -> Result<Self, LockError> {
        acquire_lock_with_options(lock_dir, options)
    }

    pub fn lock_dir(&self) -> &Path {
        &self.lock_dir
    }

    pub fn lease_dir(&self) -> &Path {
        &self.lease_dir
    }

    pub fn owner_token(&self) -> &str {
        &self.owner_token
    }

    pub fn is_compromised(&self) -> bool {
        self.compromise_error().is_some()
    }

    pub fn refresh(&self) -> Result<(), LockError> {
        refresh_lease(&self.lease_dir, &self.owner_token, self.stale_after)
    }

    pub fn release(&mut self) -> Result<(), LockReleaseError> {
        if self.released {
            return Err(LockReleaseError::AlreadyReleased {
                lock_dir: self.lock_dir.clone(),
            });
        }
        self.stop_heartbeat();
        self.released = true;

        if let Some(error) = self.compromise_error() {
            return Err(release_compromise(error));
        }

        for path in [
            self.lease_dir.join(OWNER_FILE),
            self.lease_dir.join(HEARTBEAT_FILE),
        ] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(LockReleaseError::Io {
                        operation: "remove owned lease evidence",
                        path,
                        source,
                    });
                }
            }
        }

        match fs::remove_dir(&self.lease_dir) {
            Ok(()) => Ok(()),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                Err(LockReleaseError::AlreadyReleased {
                    lock_dir: self.lock_dir.clone(),
                })
            }
            Err(source) => Err(LockReleaseError::Io {
                operation: "remove lease directory",
                path: self.lease_dir.clone(),
                source,
            }),
        }
    }

    fn compromise_error(&self) -> Option<LockError> {
        if self.compromised.load(Ordering::Acquire) {
            return Some(LockError::Compromised {
                lock_dir: self.lock_dir.clone(),
                reason: "heartbeat refresh failed".to_owned(),
            });
        }
        verify_lease(&self.lease_dir, &self.owner_token, self.stale_after).err()
    }

    fn stop_heartbeat(&mut self) {
        if let Some(sender) = self.stop_sender.take() {
            let _ = sender.send(());
        }
        if let Some(handle) = self.heartbeat_thread.take() {
            if handle.join().is_err() {
                self.compromised.store(true, Ordering::Release);
            }
        }
    }

    #[cfg(test)]
    fn stop_heartbeat_for_test(&mut self) {
        self.stop_heartbeat();
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if !self.released {
            let _ = self.release();
        }
    }
}

pub fn acquire_lock(lock_dir: impl AsRef<Path>) -> Result<LockGuard, LockError> {
    LockGuard::acquire(lock_dir)
}

pub fn acquire_lock_with_options(
    lock_dir: impl AsRef<Path>,
    options: impl Into<LockOptions>,
) -> Result<LockGuard, LockError> {
    let lock_dir = lock_dir.as_ref().to_path_buf();
    let options = options.into();
    options.validate()?;
    fs::create_dir_all(&lock_dir).map_err(|source| LockError::Io {
        operation: "create lock directory",
        path: lock_dir.clone(),
        source,
    })?;
    let sentinel = lock_dir.join(".lock");
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&sentinel)
        .map_err(|source| LockError::Io {
            operation: "create lock sentinel",
            path: sentinel,
            source,
        })?;

    let lease_dir = lock_dir.join(".lock.lock");
    let mut retries = 0;
    loop {
        match fs::create_dir(&lease_dir) {
            Ok(()) => {
                let owner_token = new_owner_token();
                if let Err(source) = fs::write(lease_dir.join(OWNER_FILE), &owner_token) {
                    let _ = fs::remove_dir_all(&lease_dir);
                    return Err(LockError::Io {
                        operation: "write lock owner",
                        path: lease_dir.join(OWNER_FILE),
                        source,
                    });
                }
                if let Err(source) =
                    fs::write(lease_dir.join(HEARTBEAT_FILE), unix_millis().to_string())
                {
                    let _ = fs::remove_dir_all(&lease_dir);
                    return Err(LockError::Io {
                        operation: "write lock heartbeat",
                        path: lease_dir.join(HEARTBEAT_FILE),
                        source,
                    });
                }
                return Ok(start_guard(lock_dir, lease_dir, owner_token, options));
            }
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
                if !lease_is_fresh(&lease_dir, options.stale_after).map_err(|source| {
                    LockError::Io {
                        operation: "inspect existing lease",
                        path: lease_dir.clone(),
                        source,
                    }
                })? {
                    match fs::remove_dir_all(&lease_dir) {
                        Ok(()) => continue,
                        Err(source) if source.kind() == io::ErrorKind::NotFound => continue,
                        Err(source) => {
                            return Err(LockError::Io {
                                operation: "remove stale lease",
                                path: lease_dir.clone(),
                                source,
                            });
                        }
                    }
                }
                if retries >= options.max_retries {
                    return Err(LockError::Contended { lock_dir });
                }
                thread::sleep(retry_delay(&options, retries));
                retries += 1;
            }
            Err(source) => {
                return Err(LockError::Io {
                    operation: "create lock lease",
                    path: lease_dir,
                    source,
                });
            }
        }
    }
}

pub fn is_lock_held(lock_dir: impl AsRef<Path>, stale_after: Duration) -> bool {
    let lease_dir = lock_dir.as_ref().join(".lock.lock");
    if fs::read_to_string(lease_dir.join(OWNER_FILE))
        .map(|owner| !owner.is_empty())
        .unwrap_or(false)
    {
        marker_is_fresh(&lease_dir.join(HEARTBEAT_FILE), stale_after).unwrap_or(false)
    } else {
        false
    }
}

pub fn is_lock_held_with_options(
    lock_dir: impl AsRef<Path>,
    options: impl Into<LockOptions>,
) -> bool {
    let options = options.into();
    is_lock_held(lock_dir, options.stale_after)
}

pub fn safe_release(guard: &mut LockGuard) -> Result<(), LockReleaseError> {
    match guard.release() {
        Ok(()) => Ok(()),
        Err(error) if error.is_expected() => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn run_guarded<T, E, F>(
    lock_dir: impl AsRef<Path>,
    options: impl Into<LockOptions>,
    operation: F,
) -> Result<T, GuardedError<E>>
where
    F: FnOnce() -> Result<T, E>,
{
    run_guarded_with_guard(lock_dir, options, |_| operation())
}

pub fn run_guarded_with_guard<T, E, F>(
    lock_dir: impl AsRef<Path>,
    options: impl Into<LockOptions>,
    operation: F,
) -> Result<T, GuardedError<E>>
where
    F: FnOnce(&LockGuard) -> Result<T, E>,
{
    let mut guard =
        LockGuard::acquire_with_options(lock_dir, options).map_err(GuardedError::Acquire)?;
    let operation_result = operation(&guard);
    let release_result = guard.release();
    match release_result {
        Err(error) if !error.is_expected() => Err(GuardedError::Release(error)),
        Err(LockReleaseError::Compromised { lock_dir, reason }) => match operation_result {
            Err(error) => Err(GuardedError::Operation(error)),
            Ok(_) => Err(GuardedError::Compromised(LockError::Compromised {
                lock_dir,
                reason,
            })),
        },
        _ => match operation_result {
            Err(error) => Err(GuardedError::Operation(error)),
            Ok(value) => {
                if let Some(error) = guard.compromise_error() {
                    Err(GuardedError::Compromised(error))
                } else {
                    Ok(value)
                }
            }
        },
    }
}

fn start_guard(
    lock_dir: PathBuf,
    lease_dir: PathBuf,
    owner_token: String,
    options: LockOptions,
) -> LockGuard {
    let (stop_sender, stop_receiver) = mpsc::channel();
    let compromised = Arc::new(AtomicBool::new(false));
    let thread_compromised = Arc::clone(&compromised);
    let thread_lease = lease_dir.clone();
    let thread_owner = owner_token.clone();
    let interval = options.heartbeat_interval();
    let stale_after = options.stale_after;
    let heartbeat_thread = thread::spawn(move || {
        heartbeat_loop(
            stop_receiver,
            thread_lease,
            thread_owner,
            stale_after,
            interval,
            thread_compromised,
        );
    });
    LockGuard {
        lock_dir,
        lease_dir,
        owner_token,
        stale_after,
        stop_sender: Some(stop_sender),
        compromised,
        heartbeat_thread: Some(heartbeat_thread),
        released: false,
    }
}

fn heartbeat_loop(
    stop_receiver: Receiver<()>,
    lease_dir: PathBuf,
    owner_token: String,
    stale_after: Duration,
    interval: Duration,
    compromised: Arc<AtomicBool>,
) {
    loop {
        match stop_receiver.recv_timeout(interval) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if refresh_lease(&lease_dir, &owner_token, stale_after).is_err() {
                    compromised.store(true, Ordering::Release);
                    break;
                }
            }
        }
    }
}

fn refresh_lease(
    lease_dir: &Path,
    owner_token: &str,
    stale_after: Duration,
) -> Result<(), LockError> {
    verify_lease(lease_dir, owner_token, stale_after)?;
    fs::write(lease_dir.join(HEARTBEAT_FILE), unix_millis().to_string()).map_err(|source| {
        LockError::Io {
            operation: "refresh lock heartbeat",
            path: lease_dir.join(HEARTBEAT_FILE),
            source,
        }
    })
}

fn verify_lease(
    lease_dir: &Path,
    owner_token: &str,
    stale_after: Duration,
) -> Result<(), LockError> {
    let lock_dir = lease_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| lease_dir.to_path_buf());
    let owner = match fs::read_to_string(lease_dir.join(OWNER_FILE)) {
        Ok(owner) => owner,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(LockError::Compromised {
                lock_dir,
                reason: "owner evidence is missing".to_owned(),
            });
        }
        Err(source) => {
            return Err(LockError::Io {
                operation: "read lock owner",
                path: lease_dir.join(OWNER_FILE),
                source,
            });
        }
    };
    if owner != owner_token {
        return Err(LockError::Compromised {
            lock_dir,
            reason: "owner token changed".to_owned(),
        });
    }
    match marker_is_fresh(&lease_dir.join(HEARTBEAT_FILE), stale_after) {
        Ok(true) => Ok(()),
        Ok(false) => Err(LockError::Compromised {
            lock_dir,
            reason: "heartbeat is stale".to_owned(),
        }),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Err(LockError::Compromised {
            lock_dir,
            reason: "heartbeat evidence is missing".to_owned(),
        }),
        Err(source) if source.kind() == io::ErrorKind::InvalidData => Err(LockError::Compromised {
            lock_dir,
            reason: "heartbeat evidence is invalid".to_owned(),
        }),
        Err(source) => Err(LockError::Io {
            operation: "read lock heartbeat",
            path: lease_dir.join(HEARTBEAT_FILE),
            source,
        }),
    }
}

fn lease_is_fresh(lease_dir: &Path, stale_after: Duration) -> io::Result<bool> {
    match marker_is_fresh(&lease_dir.join(HEARTBEAT_FILE), stale_after) {
        Ok(fresh) => Ok(fresh),
        Err(_) => metadata_is_fresh(lease_dir, stale_after),
    }
}

fn marker_is_fresh(path: &Path, stale_after: Duration) -> io::Result<bool> {
    let marker = fs::read_to_string(path)?;
    let timestamp = marker
        .trim()
        .parse::<u128>()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(unix_millis().saturating_sub(timestamp) <= stale_after.as_millis())
}

fn metadata_is_fresh(path: &Path, stale_after: Duration) -> io::Result<bool> {
    let modified = fs::metadata(path)?.modified()?;
    let age = SystemTime::now()
        .duration_since(modified)
        .unwrap_or(Duration::ZERO);
    Ok(age <= stale_after)
}

fn retry_delay(options: &LockOptions, retry: u32) -> Duration {
    let seconds =
        options.retry_backoff_min.as_secs_f64() * options.retry_backoff_factor.powi(retry as i32);
    let delay = Duration::from_secs_f64(seconds);
    delay.min(options.retry_backoff_max)
}

fn release_compromise(error: LockError) -> LockReleaseError {
    match error {
        LockError::Compromised { lock_dir, reason } => {
            LockReleaseError::Compromised { lock_dir, reason }
        }
        LockError::Io {
            operation,
            path,
            source,
        } => LockReleaseError::Io {
            operation,
            path,
            source,
        },
        other => LockReleaseError::Compromised {
            lock_dir: PathBuf::new(),
            reason: other.to_string(),
        },
    }
}

fn new_owner_token() -> String {
    let count = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{count}", unix_millis())
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::path::PathBuf;

    fn test_root(name: &str) -> PathBuf {
        let root = PathBuf::from("target").join(format!("soda-lock-{name}-{}", unix_millis()));
        fs::create_dir_all(&root).required("test root");
        root
    }

    fn fast_options() -> LockOptions {
        LockOptions::default()
            .with_stale_after(Duration::from_secs(30))
            .with_max_retries(0)
            .with_retry_backoff(1.0, Duration::ZERO, Duration::ZERO)
            .with_heartbeat_interval(Duration::from_secs(60))
    }

    #[test]
    fn defaults_match_source_timing() {
        let options = LockOptions::default();
        assert_eq!(options.stale_after, Duration::from_millis(LOCK_STALE_MS));
        assert_eq!(
            LockOptions::submit().stale_after,
            Duration::from_millis(SUBMIT_LOCK_STALE_MS)
        );
        assert_eq!(options.max_retries, 50);
        assert_eq!(options.retry_backoff_factor, 1.2);
        assert_eq!(options.retry_backoff_min, Duration::from_millis(20));
        assert_eq!(options.retry_backoff_max, Duration::from_millis(200));
    }

    #[test]
    fn acquire_release_and_held_probe() {
        let root = test_root("held");
        let mut guard = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        assert!(root.join(".lock").is_file());
        assert!(is_lock_held(&root, Duration::from_secs(30)));
        guard.release().required("release");
        assert!(!is_lock_held(&root, Duration::from_secs(30)));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn contention_is_reported_without_blocking() {
        let root = test_root("contention");
        let mut first = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        let error =
            LockGuard::acquire_with_options(&root, fast_options()).required_err("contention");
        assert!(matches!(error, LockError::Contended { .. }));
        first.release().required("release");
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn stale_lease_is_recovered() {
        let root = test_root("stale");
        let mut stale = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        stale.stop_heartbeat_for_test();
        fs::write(stale.lease_dir().join(HEARTBEAT_FILE), b"0").required("stale marker");
        let mut replacement =
            LockGuard::acquire_with_options(&root, fast_options()).required("recover");
        assert_ne!(stale.owner_token(), replacement.owner_token());
        replacement.release().required("replacement release");
        drop(stale);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn operation_error_wins_after_release() {
        let root = test_root("operation-error");
        let result = run_guarded(&root, fast_options(), || -> Result<(), &str> {
            Err("operation")
        });
        assert!(matches!(result, Err(GuardedError::Operation("operation"))));
        assert!(!is_lock_held(&root, Duration::from_secs(30)));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn compromise_is_reported_for_successful_operation() {
        let root = test_root("compromise");
        let result = run_guarded_with_guard(&root, fast_options(), |guard| {
            fs::write(guard.lease_dir().join(OWNER_FILE), b"other").required("owner mutation");
            Ok::<_, &str>(())
        });
        assert!(matches!(result, Err(GuardedError::Compromised(_))));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn safe_release_swallow_expected_outcomes() {
        let root = test_root("safe-release");
        let mut released =
            LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        released.release().required("release");
        safe_release(&mut released).required("already released");

        let mut compromised =
            LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        compromised.stop_heartbeat_for_test();
        fs::write(compromised.lease_dir().join(OWNER_FILE), b"other").required("owner mutation");
        safe_release(&mut compromised).required("compromised release");
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn unexpected_release_failure_is_not_swallowed() {
        let root = test_root("release-error");
        let mut guard = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        fs::write(guard.lease_dir().join("blocker"), b"block").required("blocker");
        let error = safe_release(&mut guard).required_err("release failure");
        assert!(matches!(error, LockReleaseError::Io { .. }));
        fs::remove_dir_all(root).required("cleanup");
    }
}
