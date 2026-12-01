use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use soda_windows::process::{query_process, ProcessQuery};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub const LOCK_OWNER_SCHEMA_VERSION: u32 = 1;
pub const LOCK_STALE_MS: u64 = 30_000;
pub const SUBMIT_LOCK_STALE_MS: u64 = 120_000;
pub const LOCK_ACQUISITION_RETRIES: u32 = 50;
pub const LOCK_RETRY_BACKOFF_FACTOR: f64 = 1.2;
pub const LOCK_RETRY_MIN_MS: u64 = 20;
pub const LOCK_RETRY_MAX_MS: u64 = 200;

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);
static HELD_LOCKS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static CURRENT_PROCESS_IDENTITY: OnceLock<CurrentProcessIdentity> = OnceLock::new();

#[derive(Debug)]
struct CurrentProcessIdentity {
    pid: u32,
    process_start_secs: Option<u64>,
    boot_time_secs: u64,
    host: String,
    command: String,
}

fn current_process_identity() -> &'static CurrentProcessIdentity {
    CURRENT_PROCESS_IDENTITY.get_or_init(|| {
        let pid = std::process::id();
        CurrentProcessIdentity {
            pid,
            process_start_secs: process_start_time_secs(pid),
            boot_time_secs: System::boot_time(),
            host: current_host_name(),
            command: current_command_summary(),
        }
    })
}

fn held_locks() -> &'static Mutex<HashSet<String>> {
    HELD_LOCKS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Canonical lock scope ranks. Multi-lock callers acquire resources in this fixed
/// ascending order to prevent lock-order inversions across commands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LockScopeKind {
    GlobalSidequestRegistry,
    ConfigFile,
    Worktree,
    RepoShelves,
    RepoResolutionCache,
    RepoRef,
    RepoUndoHistory,
    HooksDir,
    Directory,
    GitIndex,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LockMatrixEntry {
    pub scope: LockScopeKind,
    pub resource_name: &'static str,
    pub granularity: &'static str,
    pub protected_state: &'static str,
    pub lock_artifact: &'static str,
    pub writers: &'static [&'static str],
}

pub const LOCK_MATRIX: &[LockMatrixEntry] = &[
    LockMatrixEntry {
        scope: LockScopeKind::GlobalSidequestRegistry,
        resource_name: "global-sidequest-registry",
        granularity: "global-file",
        protected_state: "<profile>/sidequests.json",
        lock_artifact: "<profile>/sidequests.json.lock",
        writers: &[
            "sidequest_registry::mutate_profile_sidequests",
            "workspace_init::ensure_sidequest_registry",
            "restore::register_restored_sidequest",
            "doctor::cleanup_temp_residue",
        ],
    },
    LockMatrixEntry {
        scope: LockScopeKind::ConfigFile,
        resource_name: "config-file",
        granularity: "file",
        protected_state: "<parent>/<config-file>",
        lock_artifact: "<parent>/<config-file>.lock",
        writers: &["config::write_config_file", "doctor::cleanup_temp_residue"],
    },
    LockMatrixEntry {
        scope: LockScopeKind::Worktree,
        resource_name: "worktree",
        granularity: "worktree",
        protected_state: ".sd/worktrees/<worktree>/*",
        lock_artifact: ".sd/worktrees/<worktree>/.lock",
        writers: &[
            "worktree_lock::with_worktree_lock",
            "unsubmit::run_unsubmit",
            "lib::run_shelf_save",
            "shelf_restore::run",
            "doctor::cleanup_temp_residue",
        ],
    },
    LockMatrixEntry {
        scope: LockScopeKind::RepoShelves,
        resource_name: "repo-shelves",
        granularity: "repository-domain",
        protected_state: ".sd/shelves/index.json and .sd/shelves/*.dpk",
        lock_artifact: ".sd/shelves/.lock",
        writers: &[
            "lib::run_shelf_save",
            "lib::run_shelf_delete",
            "shelf_restore::run",
            "doctor::cleanup_temp_residue",
        ],
    },
    LockMatrixEntry {
        scope: LockScopeKind::RepoResolutionCache,
        resource_name: "repo-resolution-cache",
        granularity: "repository-domain",
        protected_state: ".sd/resolution-cache.json",
        lock_artifact: ".sd/locks/resolution-cache.lock",
        writers: &[
            "resolution_cache::record_resolutions_batch",
            "resolution_cache::record_resolution",
            "resolution_cache::record_chunk_resolution",
        ],
    },
    LockMatrixEntry {
        scope: LockScopeKind::RepoRef,
        resource_name: "repo-ref",
        granularity: "repository-ref",
        protected_state: "canonical branch/ref update",
        lock_artifact: ".sd/locks/refs/<sha1>.lock",
        writers: &["unsubmit::run_unsubmit"],
    },
    LockMatrixEntry {
        scope: LockScopeKind::RepoUndoHistory,
        resource_name: "repo-undo-history",
        granularity: "repository-domain",
        protected_state: ".sd/journal/undo/history.json and snapshots",
        lock_artifact: ".sd/journal/undo/.lock",
        writers: &[
            "undo::record_undo_entry",
            "undo::clear_undo_history",
            "undo::undo_last",
        ],
    },
    LockMatrixEntry {
        scope: LockScopeKind::HooksDir,
        resource_name: "hooks-dir",
        granularity: "hooks-directory",
        protected_state: ".sd/git-hooks or .git/hooks managed interlock",
        lock_artifact: "<hooks-dir>/.lock",
        writers: &[
            "interlock::install_git_interlock",
            "hook_recovery::recover_hooks",
        ],
    },
    LockMatrixEntry {
        scope: LockScopeKind::Directory,
        resource_name: "directory",
        granularity: "directory",
        protected_state: "explicit target directory",
        lock_artifact: "<dir>/.lock",
        writers: &["locks::acquire_lock", "doctor::cleanup_temp_residue"],
    },
    LockMatrixEntry {
        scope: LockScopeKind::GitIndex,
        resource_name: "git-index",
        granularity: "git-index",
        protected_state: "<git-dir>/index via <git-dir>/index.lock",
        lock_artifact: "<git-dir>/index.lock + <git-dir>/index.lock.soda-owner",
        writers: &[
            "git_engine::write_index_transaction",
            "doctor::git_index_lock_check",
        ],
    },
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LockResource {
    scope: LockScopeKind,
    label: String,
    lock_file: PathBuf,
}

impl LockResource {
    pub fn global_sidequest_registry(profile_dir: impl AsRef<Path>) -> Self {
        let profile = normalize_lock_root(profile_dir.as_ref());
        Self {
            scope: LockScopeKind::GlobalSidequestRegistry,
            label: "global:sidequest-registry".to_owned(),
            lock_file: profile.join("sidequests.json.lock"),
        }
    }

    pub fn config_file(config_path: impl AsRef<Path>) -> Self {
        let config_path = normalize_lock_root(config_path.as_ref());
        let parent = config_path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = config_path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("config.json");
        Self {
            scope: LockScopeKind::ConfigFile,
            label: format!("config:{file_name}"),
            lock_file: parent.join(format!("{file_name}.lock")),
        }
    }

    pub fn worktree(workspace_root: impl AsRef<Path>, worktree: &str) -> Self {
        let dir = normalize_lock_root(workspace_root.as_ref())
            .join("worktrees")
            .join(worktree);
        Self {
            scope: LockScopeKind::Worktree,
            label: format!("worktree:{worktree}"),
            lock_file: dir.join(".lock"),
        }
    }

    pub fn repo_shelves(workspace_root: impl AsRef<Path>) -> Self {
        let dir = normalize_lock_root(workspace_root.as_ref()).join("shelves");
        Self {
            scope: LockScopeKind::RepoShelves,
            label: "repo:shelves".to_owned(),
            lock_file: dir.join(".lock"),
        }
    }

    pub fn repo_resolution_cache(workspace_root: impl AsRef<Path>) -> Self {
        let dir = normalize_lock_root(workspace_root.as_ref()).join("locks");
        Self {
            scope: LockScopeKind::RepoResolutionCache,
            label: "repo:resolution-cache".to_owned(),
            lock_file: dir.join("resolution-cache.lock"),
        }
    }

    pub fn repo_ref(workspace_root: impl AsRef<Path>, canonical_ref: &str) -> Self {
        let normalized_ref = canonical_ref.trim();
        let digest = sha1_hex(&[normalized_ref]);
        let refs_dir = normalize_lock_root(workspace_root.as_ref())
            .join("locks")
            .join("refs");
        Self {
            scope: LockScopeKind::RepoRef,
            label: format!("ref:{normalized_ref}"),
            lock_file: refs_dir.join(format!("{digest}.lock")),
        }
    }

    pub fn repo_undo_history(workspace_root: impl AsRef<Path>) -> Self {
        let dir = normalize_lock_root(workspace_root.as_ref())
            .join("journal")
            .join("undo");
        Self {
            scope: LockScopeKind::RepoUndoHistory,
            label: "repo:undo-history".to_owned(),
            lock_file: dir.join(".lock"),
        }
    }

    pub fn hooks_dir(hooks_dir: impl AsRef<Path>) -> Self {
        let dir = normalize_lock_root(hooks_dir.as_ref());
        Self {
            scope: LockScopeKind::HooksDir,
            label: format!("hooks:{}", dir.display()),
            lock_file: dir.join(".lock"),
        }
    }

    pub fn git_index(git_dir: impl AsRef<Path>) -> Self {
        let dir = normalize_lock_root(git_dir.as_ref());
        Self {
            scope: LockScopeKind::GitIndex,
            label: "git-index".to_owned(),
            lock_file: dir.join("index.lock"),
        }
    }

    pub fn directory(lock_dir: impl AsRef<Path>) -> Self {
        let dir = normalize_lock_root(lock_dir.as_ref());
        Self {
            scope: LockScopeKind::Directory,
            label: format!("dir:{}", dir.display()),
            lock_file: dir.join(".lock"),
        }
    }

    /// Maps a canonical Soda JSON target path (used by temp-residue cleanup)
    /// to the same lock resource its writer acquires.
    pub fn for_target_file(target_path: impl AsRef<Path>) -> Self {
        let target = normalize_lock_root(target_path.as_ref());
        let parent = target
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        match target.file_name().and_then(|name| name.to_str()) {
            Some("sidequests.json") => Self::global_sidequest_registry(parent),
            Some("config.json") => Self::config_file(&target),
            _ => Self::directory(parent),
        }
    }

    pub fn scope(&self) -> LockScopeKind {
        self.scope
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn lock_file(&self) -> &Path {
        &self.lock_file
    }

    pub fn owner_metadata_path(&self) -> PathBuf {
        owner_metadata_path_for(&self.lock_file)
    }

    fn sort_key(&self) -> (LockScopeKind, String) {
        (self.scope, canonical_key_text(&self.lock_file))
    }
}

impl Ord for LockResource {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl PartialOrd for LockResource {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockFileIdentity {
    pub device_id: u64,
    pub file_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockOwnerRecord {
    pub schema_version: u32,
    pub resource: String,
    pub scope: LockScopeKind,
    pub pid: u32,
    pub process_start_secs: Option<u64>,
    pub boot_time_secs: u64,
    pub host: String,
    pub command: String,
    pub acquired_at_ms: u64,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_file_id: Option<LockFileIdentity>,
}

impl LockOwnerRecord {
    pub fn current(resource: &LockResource, token: impl Into<String>) -> Self {
        let identity = current_process_identity();
        Self {
            schema_version: LOCK_OWNER_SCHEMA_VERSION,
            resource: resource.label().to_owned(),
            scope: resource.scope(),
            pid: identity.pid,
            process_start_secs: identity.process_start_secs,
            boot_time_secs: identity.boot_time_secs,
            host: identity.host.clone(),
            command: identity.command.clone(),
            acquired_at_ms: unix_millis_u64(),
            token: token.into(),
            lock_file_id: None,
        }
    }

    pub fn format_summary(&self, now_ms: u64) -> String {
        let age_secs = now_ms.saturating_sub(self.acquired_at_ms) / 1000;
        format!(
            "pid={} cmd=\"{}\" resource={} age={}s host={}",
            self.pid, self.command, self.resource, age_secs, self.host
        )
    }
}

#[derive(Debug)]
pub struct LockSet {
    guards: Vec<LockGuard>,
    released: bool,
}

impl LockSet {
    pub fn acquire(
        resources: &[LockResource],
        options: impl Into<LockOptions>,
    ) -> Result<Self, LockError> {
        let options = options.into();
        let ordered = order_unique_resources(resources);
        let mut guards = Vec::with_capacity(ordered.len());
        for resource in ordered {
            match acquire_resource(&resource, options.clone()) {
                Ok(guard) => guards.push(guard),
                Err(error) => {
                    for mut held in guards.into_iter().rev() {
                        let _ = safe_release(&mut held);
                    }
                    return Err(error);
                }
            }
        }
        Ok(Self {
            guards,
            released: false,
        })
    }

    pub fn len(&self) -> usize {
        self.guards.len()
    }

    pub fn is_empty(&self) -> bool {
        self.guards.is_empty()
    }

    pub fn guards(&self) -> &[LockGuard] {
        &self.guards
    }

    pub fn release(&mut self) -> Result<(), LockReleaseError> {
        if self.released {
            return Ok(());
        }
        self.released = true;
        let mut first_error = None;
        for guard in self.guards.iter_mut().rev() {
            if let Err(error) = safe_release(guard) {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for LockSet {
    fn drop(&mut self) {
        if !self.released {
            let _ = self.release();
        }
    }
}

pub fn order_unique_resources(resources: &[LockResource]) -> Vec<LockResource> {
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    let mut sorted = resources.to_vec();
    sorted.sort();
    for resource in sorted {
        if seen.insert(resource.sort_key()) {
            ordered.push(resource);
        }
    }
    ordered
}

pub fn owner_metadata_path_for(lock_file: &Path) -> PathBuf {
    let mut os_name = lock_file.as_os_str().to_os_string();
    os_name.push(".owner");
    PathBuf::from(os_name)
}

pub fn git_lock_owner_path(lock_path: &Path) -> PathBuf {
    let mut os_name = lock_path.as_os_str().to_os_string();
    os_name.push(".soda-owner");
    PathBuf::from(os_name)
}

fn git_lock_reclaim_path(lock_path: &Path) -> PathBuf {
    let mut os_name = lock_path.as_os_str().to_os_string();
    os_name.push(".soda-reclaim");
    PathBuf::from(os_name)
}

// Serializes Soda index.lock acquisition, dead-owner reclamation, and token-checked
// sidecar cleanup across threads and OS processes so two reclaimers can never race
// and delete a newly acquired live index.lock.
struct GitReclaimGuard {
    lock_key: String,
    file: Option<File>,
}

impl GitReclaimGuard {
    fn try_acquire(lock_path: &Path) -> Result<Option<Self>, io::Error> {
        let reclaim_path = git_lock_reclaim_path(lock_path);
        let lock_key = canonical_key_text(&reclaim_path);
        if !try_claim_in_process_lock(&lock_key) {
            return Ok(None);
        }
        let file = match OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&reclaim_path)
        {
            Ok(file) => file,
            Err(error) => {
                release_in_process_lock(&lock_key);
                return Err(error);
            }
        };
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                lock_key,
                file: Some(file),
            })),
            Err(TryLockError::WouldBlock) => {
                drop(file);
                release_in_process_lock(&lock_key);
                Ok(None)
            }
            Err(TryLockError::Error(error)) => {
                drop(file);
                release_in_process_lock(&lock_key);
                Err(error)
            }
        }
    }
}

impl Drop for GitReclaimGuard {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            drop(file);
        }
        release_in_process_lock(&self.lock_key);
    }
}

// `sysinfo::System::boot_time()` computes `now - uptime` in whole seconds and
// can jitter by +/- 1s across samples. A 5-second tolerance avoids false dead
// classification on rounding boundaries while still catching real host reboots.
const BOOT_TIME_TOLERANCE_SECS: u64 = 5;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GitLockOwnership {
    SodaLive(LockOwnerRecord),
    SodaDead(LockOwnerRecord),
    HostMismatch(LockOwnerRecord),
    Foreign,
}

#[derive(Debug)]
pub enum GitIndexAcquireError {
    Locked(String),
    Io { path: PathBuf, source: io::Error },
}

#[cfg(windows)]
fn lock_file_identity_from_file(file: &File) -> io::Result<LockFileIdentity> {
    let identity = soda_windows::file_id::file_identity_from_file(file)?;
    Ok(LockFileIdentity {
        device_id: identity.volume_serial,
        file_id: identity.file_id,
    })
}

#[cfg(windows)]
pub fn lock_file_identity(lock_path: &Path) -> io::Result<LockFileIdentity> {
    let identity = soda_windows::file_id::file_identity_no_follow(lock_path)?;
    Ok(LockFileIdentity {
        device_id: identity.volume_serial,
        file_id: identity.file_id,
    })
}

#[cfg(windows)]
fn delete_git_lock_if_identity_matches(
    lock_path: &Path,
    expected: &LockFileIdentity,
) -> io::Result<bool> {
    let win_expected = soda_windows::file_id::WindowsFileIdentity {
        volume_serial: expected.device_id,
        file_id: expected.file_id.clone(),
    };
    soda_windows::file_id::delete_if_identity_matches(lock_path, &win_expected)
}

#[cfg(unix)]
fn unix_identity_from_metadata(metadata: &fs::Metadata) -> LockFileIdentity {
    use std::os::unix::fs::MetadataExt;
    let birthtime = metadata
        .created()
        .ok()
        .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
        .map(|duration| format!(":b{}", duration.as_nanos()))
        .unwrap_or_default();
    LockFileIdentity {
        device_id: metadata.dev(),
        file_id: format!("ino:{:016x}{birthtime}", metadata.ino()),
    }
}

#[cfg(unix)]
fn lock_file_identity_from_file(file: &File) -> io::Result<LockFileIdentity> {
    Ok(unix_identity_from_metadata(&file.metadata()?))
}

#[cfg(unix)]
pub fn lock_file_identity(lock_path: &Path) -> io::Result<LockFileIdentity> {
    let metadata = fs::symlink_metadata(lock_path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "lock path is not a regular file",
        ));
    }
    Ok(unix_identity_from_metadata(&metadata))
}

#[cfg(unix)]
fn delete_git_lock_if_identity_matches(
    lock_path: &Path,
    expected: &LockFileIdentity,
) -> io::Result<bool> {
    let actual = match lock_file_identity(lock_path) {
        Ok(identity) => identity,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if &actual != expected {
        return Ok(false);
    }
    match fs::remove_file(lock_path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn classify_git_lock_owner(lock_path: &Path) -> GitLockOwnership {
    let owner_path = git_lock_owner_path(lock_path);
    let Some(owner) = read_owner_record(&owner_path) else {
        return GitLockOwnership::Foreign;
    };
    // Require positive proof that the live index.lock is the exact file instance
    // recorded by this sidecar. Missing or mismatched identity fails closed as
    // Foreign so a stale Soda sidecar can never unlink a raw Git lock.
    let Some(expected_file_id) = owner.lock_file_id.as_ref() else {
        return GitLockOwnership::Foreign;
    };
    let Ok(metadata) = fs::symlink_metadata(lock_path) else {
        return GitLockOwnership::Foreign;
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return GitLockOwnership::Foreign;
    }
    let Ok(actual_file_id) = lock_file_identity(lock_path) else {
        return GitLockOwnership::Foreign;
    };
    if &actual_file_id != expected_file_id {
        return GitLockOwnership::Foreign;
    }

    let identity = current_process_identity();
    if owner.host != identity.host {
        return GitLockOwnership::HostMismatch(owner);
    }
    if owner.pid == 0
        || owner.boot_time_secs.abs_diff(identity.boot_time_secs) > BOOT_TIME_TOLERANCE_SECS
    {
        return GitLockOwnership::SodaDead(owner);
    }
    match process_start_time_secs(owner.pid) {
        None => GitLockOwnership::SodaDead(owner),
        Some(actual_start)
            if owner
                .process_start_secs
                .is_some_and(|recorded| recorded != actual_start) =>
        {
            GitLockOwnership::SodaDead(owner)
        }
        Some(_) => GitLockOwnership::SodaLive(owner),
    }
}

fn write_git_lock_owner_with_identity(
    lock_path: &Path,
    file_identity: LockFileIdentity,
) -> Result<LockOwnerRecord, io::Error> {
    let git_dir = lock_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let resource = LockResource::git_index(git_dir);
    let mut owner = LockOwnerRecord::current(&resource, new_owner_token());
    owner.lock_file_id = Some(file_identity);
    let payload = serde_json::to_vec_pretty(&owner)
        .map_err(|source| io::Error::new(io::ErrorKind::InvalidData, source))?;
    fs::write(git_lock_owner_path(lock_path), payload)?;
    Ok(owner)
}

pub fn write_git_lock_owner(lock_path: &Path) -> Result<LockOwnerRecord, io::Error> {
    let file_identity = lock_file_identity(lock_path)?;
    write_git_lock_owner_with_identity(lock_path, file_identity)
}

pub fn remove_git_lock_owner(lock_path: &Path) {
    let _ = fs::remove_file(git_lock_owner_path(lock_path));
}

pub fn remove_owned_git_index_lock(lock_path: &Path, owner: &LockOwnerRecord) -> io::Result<()> {
    let Some(expected) = owner.lock_file_id.as_ref() else {
        return Ok(());
    };
    let _ = delete_git_lock_if_identity_matches(lock_path, expected)?;
    Ok(())
}

pub fn release_git_lock_owner(lock_path: &Path, expected_token: &str) {
    let Ok(Some(_guard)) = GitReclaimGuard::try_acquire(lock_path) else {
        return;
    };
    let owner_path = git_lock_owner_path(lock_path);
    if read_owner_record(&owner_path).is_some_and(|current| current.token == expected_token) {
        let _ = fs::remove_file(owner_path);
    }
}

fn reclaim_dead_soda_git_lock_locked(
    lock_path: &Path,
) -> Result<Option<LockOwnerRecord>, io::Error> {
    let metadata = match fs::symlink_metadata(lock_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            remove_git_lock_owner(lock_path);
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Ok(None);
    }
    let GitLockOwnership::SodaDead(owner) = classify_git_lock_owner(lock_path) else {
        return Ok(None);
    };
    let Some(expected_file_id) = owner.lock_file_id.as_ref() else {
        return Ok(None);
    };
    if !delete_git_lock_if_identity_matches(lock_path, expected_file_id)? {
        return Ok(None);
    }
    let owner_path = git_lock_owner_path(lock_path);
    if read_owner_record(&owner_path).is_some_and(|current| current.token == owner.token) {
        let _ = fs::remove_file(owner_path);
    }
    Ok(Some(owner))
}

pub fn reclaim_dead_soda_git_lock(lock_path: &Path) -> Result<Option<LockOwnerRecord>, io::Error> {
    let Some(_guard) = GitReclaimGuard::try_acquire(lock_path)? else {
        return Ok(None);
    };
    reclaim_dead_soda_git_lock_locked(lock_path)
}

pub fn acquire_git_index_lock(
    lock_path: &Path,
) -> Result<(File, LockOwnerRecord), GitIndexAcquireError> {
    let _guard = match GitReclaimGuard::try_acquire(lock_path) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            return Err(GitIndexAcquireError::Locked(format_git_lock_diagnostic(
                lock_path,
            )));
        }
        Err(source) => {
            return Err(GitIndexAcquireError::Io {
                path: git_lock_reclaim_path(lock_path),
                source,
            });
        }
    };

    let file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lock_path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // Reclaim once while holding the exclusive reclaim guard so no racing
            // Soda process can delete a replacement lock created by the winner.
            let reclaimed = reclaim_dead_soda_git_lock_locked(lock_path).map_err(|source| {
                GitIndexAcquireError::Io {
                    path: lock_path.to_path_buf(),
                    source,
                }
            })?;
            if reclaimed.is_some() {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(lock_path)
                    .map_err(|retry_error| {
                        if retry_error.kind() == io::ErrorKind::AlreadyExists {
                            GitIndexAcquireError::Locked(format_git_lock_diagnostic(lock_path))
                        } else {
                            GitIndexAcquireError::Io {
                                path: lock_path.to_path_buf(),
                                source: retry_error,
                            }
                        }
                    })?
            } else {
                return Err(GitIndexAcquireError::Locked(format_git_lock_diagnostic(
                    lock_path,
                )));
            }
        }
        Err(source) => {
            return Err(GitIndexAcquireError::Io {
                path: lock_path.to_path_buf(),
                source,
            });
        }
    };

    let owner_result = lock_file_identity_from_file(&file)
        .and_then(|file_identity| write_git_lock_owner_with_identity(lock_path, file_identity));
    match owner_result {
        Ok(owner) => Ok((file, owner)),
        Err(source) => {
            drop(file);
            let _ = fs::remove_file(lock_path);
            Err(GitIndexAcquireError::Io {
                path: git_lock_owner_path(lock_path),
                source,
            })
        }
    }
}

pub fn format_git_lock_diagnostic(lock_path: &Path) -> String {
    let now_ms = unix_millis_u64();
    match classify_git_lock_owner(lock_path) {
        GitLockOwnership::SodaLive(owner) => format!(
            "the index is locked: {} (held by {})",
            lock_path.display(),
            owner.format_summary(now_ms)
        ),
        GitLockOwnership::HostMismatch(owner) => format!(
            "the index is locked: {} (held by {} on another host; current host={}; refusing auto-reclaim)",
            lock_path.display(),
            owner.format_summary(now_ms),
            current_host_name()
        ),
        GitLockOwnership::SodaDead(owner) => format!(
            "the index is locked: {} (dead owner {})",
            lock_path.display(),
            owner.format_summary(now_ms)
        ),
        GitLockOwnership::Foreign => format!("the index is locked: {}", lock_path.display()),
    }
}

pub fn current_unix_millis() -> u64 {
    unix_millis_u64()
}

pub fn acquire_resource(
    resource: &LockResource,
    options: impl Into<LockOptions>,
) -> Result<LockGuard, LockError> {
    LockGuard::acquire_resource(resource, options)
}

pub fn is_resource_locked(resource: &LockResource) -> bool {
    let lock_file = resource.lock_file();
    let lock_key = canonical_key_text(lock_file);
    if is_in_process_lock_held(&lock_key) {
        return true;
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).open(lock_file) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(_)) => false,
    }
}

pub fn read_owner_record(owner_path: &Path) -> Option<LockOwnerRecord> {
    let raw = fs::read_to_string(owner_path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn try_claim_in_process_lock(key: &str) -> bool {
    let mut held = held_locks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    held.insert(key.to_owned())
}

fn release_in_process_lock(key: &str) {
    let mut held = held_locks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    held.remove(key);
}

fn is_in_process_lock_held(key: &str) -> bool {
    let held = held_locks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    held.contains(key)
}

pub fn run_guarded_resource<T, E, F>(
    resource: &LockResource,
    options: impl Into<LockOptions>,
    operation: F,
) -> Result<T, GuardedError<E>>
where
    F: FnOnce() -> Result<T, E>,
{
    let mut guard = acquire_resource(resource, options).map_err(GuardedError::Acquire)?;
    let operation_result = operation();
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
            Ok(value) => Ok(value),
        },
    }
}

pub fn run_guarded_resources<T, E, F>(
    resources: &[LockResource],
    options: impl Into<LockOptions>,
    operation: F,
) -> Result<T, GuardedError<E>>
where
    F: FnOnce() -> Result<T, E>,
{
    let mut lock_set = LockSet::acquire(resources, options).map_err(GuardedError::Acquire)?;
    let outcome = operation();
    let release_result = lock_set.release();
    match (outcome, release_result) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(error)) => Err(GuardedError::Release(error)),
        (Err(error), _) => Err(GuardedError::Operation(error)),
    }
}

fn sha1_hex(parts: &[&str]) -> String {
    let mut hasher = Sha1::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            hasher.update(b"\0");
        }
        hasher.update(part.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn normalize_lock_root(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let mut missing = Vec::new();
    let mut current = path;
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            missing.push(name.to_os_string());
        }
        let anchor = if parent.as_os_str().is_empty() {
            if path.is_relative() {
                Path::new(".")
            } else {
                break;
            }
        } else {
            parent
        };
        if let Ok(mut canonical_ancestor) = fs::canonicalize(anchor) {
            for component in missing.into_iter().rev() {
                canonical_ancestor.push(component);
            }
            return canonical_ancestor;
        }
        if parent.as_os_str().is_empty() {
            break;
        }
        current = parent;
    }
    path.to_path_buf()
}

fn canonical_key_text(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        normalized.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

pub(crate) fn process_start_time_secs(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    match query_process(pid) {
        ProcessQuery::Alive { start_time_secs } => Some(start_time_secs),
        ProcessQuery::NotRunning => None,
        ProcessQuery::Fallback => {
            let mut system = System::new();
            let process_id = Pid::from_u32(pid);
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[process_id]),
                true,
                ProcessRefreshKind::nothing(),
            );
            system
                .process(process_id)
                .map(|process| process.start_time())
        }
    }
}

pub(crate) fn is_process_alive(pid: u32) -> bool {
    process_start_time_secs(pid).is_some()
}

fn current_host_name() -> String {
    System::host_name()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "unknown-host".to_owned())
}

fn current_command_summary() -> String {
    let args: Vec<String> = std::env::args().take(6).collect();
    if args.is_empty() {
        return "sd".to_owned();
    }
    let mut summary = Vec::with_capacity(args.len());
    if let Some(program) = args.first() {
        let name = Path::new(program)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(program.as_str());
        summary.push(name.to_owned());
    }
    for arg in args.iter().skip(1) {
        summary.push(arg.clone());
    }
    summary.join(" ")
}

fn unix_millis_u64() -> u64 {
    u64::try_from(unix_millis()).unwrap_or(u64::MAX)
}

#[derive(Clone, Debug, PartialEq)]
pub struct LockOptions {
    pub stale_after: Duration,
    pub max_retries: u32,
    pub retry_backoff_factor: f64,
    pub retry_backoff_min: Duration,
    pub retry_backoff_max: Duration,
}

impl Default for LockOptions {
    fn default() -> Self {
        Self {
            stale_after: Duration::from_millis(LOCK_STALE_MS),
            max_retries: LOCK_ACQUISITION_RETRIES,
            retry_backoff_factor: LOCK_RETRY_BACKOFF_FACTOR,
            retry_backoff_min: Duration::from_millis(LOCK_RETRY_MIN_MS),
            retry_backoff_max: Duration::from_millis(LOCK_RETRY_MAX_MS),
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
        Ok(())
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
        resource: String,
        owner: Option<Box<LockOwnerRecord>>,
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
            Self::Contended {
                lock_dir,
                resource,
                owner,
            } => match owner {
                Some(record) => {
                    let summary = record.format_summary(unix_millis_u64());
                    let local_host = current_host_name();
                    if record.host != local_host {
                        write!(
                            formatter,
                            "lock is held at {} ({summary}; host mismatch with local host={local_host}; cross-host locking is unsupported)",
                            lock_dir.display()
                        )
                    } else {
                        write!(
                            formatter,
                            "lock is held at {} ({summary})",
                            lock_dir.display()
                        )
                    }
                }
                None => write!(
                    formatter,
                    "lock is held at {} (resource={resource})",
                    lock_dir.display()
                ),
            },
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
    lock_file: PathBuf,
    owner_path: PathBuf,
    lock_key: String,
    owner_token: String,
    owner_record: LockOwnerRecord,
    file: Option<File>,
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
        Self::acquire_resource(&LockResource::directory(lock_dir), options)
    }

    pub fn acquire_resource(
        resource: &LockResource,
        options: impl Into<LockOptions>,
    ) -> Result<Self, LockError> {
        let options = options.into();
        options.validate()?;
        let lock_file = resource.lock_file().to_path_buf();
        let lock_dir = lock_file
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| lock_file.clone());
        fs::create_dir_all(&lock_dir).map_err(|source| LockError::Io {
            operation: "create lock directory",
            path: lock_dir.clone(),
            source,
        })?;
        let lock_key = canonical_key_text(&lock_file);
        let owner_path = owner_metadata_path_for(&lock_file);

        let mut retries = 0;
        loop {
            if !try_claim_in_process_lock(&lock_key) {
                if retries >= options.max_retries {
                    return Err(LockError::Contended {
                        lock_dir: lock_file.clone(),
                        resource: resource.label().to_owned(),
                        owner: read_owner_record(&owner_path).map(Box::new),
                    });
                }
                thread::sleep(retry_delay(&options, retries));
                retries += 1;
                continue;
            }

            // Open without truncating or unlinking so concurrent contenders on the
            // same inode never race on file replacement or wipe another owner's lock.
            let file = match OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&lock_file)
            {
                Ok(file) => file,
                Err(source) => {
                    release_in_process_lock(&lock_key);
                    return Err(LockError::Io {
                        operation: "open lock file",
                        path: lock_file,
                        source,
                    });
                }
            };

            match file.try_lock() {
                Ok(()) => {
                    let owner_token = new_owner_token();
                    let owner_record = LockOwnerRecord::current(resource, owner_token.clone());
                    let payload = serde_json::to_vec_pretty(&owner_record).map_err(|source| {
                        let _ = file.unlock();
                        release_in_process_lock(&lock_key);
                        LockError::Io {
                            operation: "serialize lock owner",
                            path: owner_path.clone(),
                            source: io::Error::new(io::ErrorKind::InvalidData, source),
                        }
                    })?;
                    if let Err(source) = fs::write(&owner_path, payload) {
                        let _ = file.unlock();
                        release_in_process_lock(&lock_key);
                        return Err(LockError::Io {
                            operation: "write lock owner",
                            path: owner_path,
                            source,
                        });
                    }
                    return Ok(Self {
                        lock_dir,
                        lock_file,
                        owner_path,
                        lock_key,
                        owner_token,
                        owner_record,
                        file: Some(file),
                        released: false,
                    });
                }
                Err(TryLockError::WouldBlock) => {
                    drop(file);
                    release_in_process_lock(&lock_key);
                    if retries >= options.max_retries {
                        return Err(LockError::Contended {
                            lock_dir: lock_file.clone(),
                            resource: resource.label().to_owned(),
                            owner: read_owner_record(&owner_path).map(Box::new),
                        });
                    }
                    thread::sleep(retry_delay(&options, retries));
                    retries += 1;
                }
                Err(TryLockError::Error(source)) => {
                    drop(file);
                    release_in_process_lock(&lock_key);
                    return Err(LockError::Io {
                        operation: "acquire OS file lock",
                        path: lock_file,
                        source,
                    });
                }
            }
        }
    }

    pub fn lock_dir(&self) -> &Path {
        &self.lock_dir
    }

    pub fn lock_file(&self) -> &Path {
        &self.lock_file
    }

    pub fn owner_metadata_path(&self) -> &Path {
        &self.owner_path
    }

    pub fn owner_token(&self) -> &str {
        &self.owner_token
    }

    pub fn owner_record(&self) -> &LockOwnerRecord {
        &self.owner_record
    }

    pub fn is_compromised(&self) -> bool {
        self.verify_owner().is_err()
    }

    pub fn refresh(&self) -> Result<(), LockError> {
        self.verify_owner()
    }

    pub fn release(&mut self) -> Result<(), LockReleaseError> {
        if self.released {
            return Err(LockReleaseError::AlreadyReleased {
                lock_dir: self.lock_dir.clone(),
            });
        }
        self.released = true;

        let verify_result = self.verify_owner();
        let owner_remove_result = if verify_result.is_ok() {
            match fs::remove_file(&self.owner_path) {
                Ok(()) => Ok(()),
                Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(source) => Err(LockReleaseError::Io {
                    operation: "remove lock owner metadata",
                    path: self.owner_path.clone(),
                    source,
                }),
            }
        } else {
            Ok(())
        };

        // Always unlock the OS handle and clear in-process state before returning
        // any error so neither OS locks nor in-process slots can leak.
        let unlock_result = if let Some(file) = self.file.take() {
            let result = file.unlock();
            drop(file);
            result.map_err(|source| LockReleaseError::Io {
                operation: "unlock OS lock file",
                path: self.lock_file.clone(),
                source,
            })
        } else {
            Ok(())
        };
        release_in_process_lock(&self.lock_key);

        if let Err(error) = verify_result {
            return Err(release_compromise(error));
        }
        owner_remove_result?;
        unlock_result
    }

    fn verify_owner(&self) -> Result<(), LockError> {
        if self.file.is_none() {
            return Err(LockError::Compromised {
                lock_dir: self.lock_dir.clone(),
                reason: "OS file lock handle is no longer held".to_owned(),
            });
        }
        let raw = match fs::read_to_string(&self.owner_path) {
            Ok(raw) => raw,
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Err(LockError::Compromised {
                    lock_dir: self.lock_dir.clone(),
                    reason: "owner evidence is missing".to_owned(),
                });
            }
            Err(source) => {
                return Err(LockError::Io {
                    operation: "read lock owner",
                    path: self.owner_path.clone(),
                    source,
                });
            }
        };
        let record: LockOwnerRecord =
            serde_json::from_str(&raw).map_err(|_| LockError::Compromised {
                lock_dir: self.lock_dir.clone(),
                reason: "owner metadata is invalid".to_owned(),
            })?;
        if record.token != self.owner_token {
            return Err(LockError::Compromised {
                lock_dir: self.lock_dir.clone(),
                reason: "owner token changed".to_owned(),
            });
        }
        Ok(())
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
    acquire_resource(&LockResource::directory(lock_dir), options)
}

pub fn is_lock_held(lock_dir: impl AsRef<Path>, _stale_after: Duration) -> bool {
    is_resource_locked(&LockResource::directory(lock_dir))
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
            Ok(value) => Ok(value),
        },
    }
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
        assert!(root.join(".lock.owner").is_file());
        assert!(!root.join(".lock.lock").exists());
        assert!(is_lock_held(&root, Duration::from_secs(30)));
        guard.release().required("release");
        assert!(!root.join(".lock.owner").exists());
        assert!(!is_lock_held(&root, Duration::from_secs(30)));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn contention_is_reported_with_owner_diagnostics() {
        let root = test_root("contention");
        let mut first = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        let error =
            LockGuard::acquire_with_options(&root, fast_options()).required_err("contention");
        assert!(matches!(error, LockError::Contended { .. }));
        let message = error.to_string();
        assert!(message.contains(&format!("pid={}", std::process::id())));
        assert!(message.contains("age="));
        first.release().required("release");
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn host_mismatch_is_reported_in_contention_diagnostic() {
        let root = test_root("host-mismatch");
        let resource = LockResource::worktree(root.join(".sd"), "main");
        let mut owner = LockOwnerRecord::current(&resource, "tok-remote");
        owner.host = "remote-different-host.invalid".to_owned();
        let error = LockError::Contended {
            lock_dir: resource.lock_file().to_path_buf(),
            resource: resource.label().to_owned(),
            owner: Some(Box::new(owner)),
        };
        let message = error.to_string();
        assert!(message.contains("host mismatch"));
        assert!(message.contains("remote-different-host.invalid"));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn leftover_owner_sidecar_without_os_lock_is_overwritten_immediately() {
        let root = test_root("leftover-owner");
        let resource = LockResource::worktree(root.join(".sd"), "main");
        fs::create_dir_all(resource.lock_file().parent().required("parent")).required("create dir");
        fs::write(resource.lock_file(), b"").required("write empty lock");
        let mut dead_owner = LockOwnerRecord::current(&resource, "dead-token");
        dead_owner.pid = u32::MAX;
        fs::write(
            resource.owner_metadata_path(),
            serde_json::to_vec_pretty(&dead_owner).required("serialize"),
        )
        .required("write leftover owner");

        let mut acquired =
            LockGuard::acquire_resource(&resource, fast_options()).required("immediate self-heal");
        assert_eq!(acquired.owner_record().pid, std::process::id());
        assert_ne!(acquired.owner_token(), "dead-token");
        acquired.release().required("release");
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
            let mut tampered = guard.owner_record().clone();
            tampered.token = "other-token".to_owned();
            fs::write(
                guard.owner_metadata_path(),
                serde_json::to_vec(&tampered).required("serialize tampered"),
            )
            .required("owner mutation");
            Ok::<_, &str>(())
        });
        assert!(matches!(result, Err(GuardedError::Compromised(_))));
        assert!(!is_lock_held(&root, Duration::from_secs(30)));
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
        fs::remove_file(compromised.owner_metadata_path()).required("remove owner");
        safe_release(&mut compromised).required("compromised release");
        assert!(!is_lock_held(&root, Duration::from_secs(30)));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn unexpected_release_failure_is_not_swallowed() {
        let root = test_root("release-error");
        let mut guard = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
        let owner_path = guard.owner_metadata_path().to_path_buf();
        fs::remove_file(&owner_path).required("remove owner file");
        fs::create_dir(&owner_path).required("replace owner with directory");
        let error = safe_release(&mut guard).required_err("release failure");
        assert!(matches!(error, LockReleaseError::Io { .. }));
        assert!(!is_lock_held(&root, Duration::from_secs(30)));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn lock_matrix_covers_all_canonical_scopes_without_duplicates() {
        let mut scopes = BTreeSet::new();
        let mut names = BTreeSet::new();
        for entry in LOCK_MATRIX {
            assert!(scopes.insert(entry.scope), "duplicate scope in LOCK_MATRIX");
            assert!(
                names.insert(entry.resource_name),
                "duplicate resource_name in LOCK_MATRIX"
            );
            assert!(!entry.writers.is_empty(), "matrix entry must list writers");
            assert!(!entry.lock_artifact.is_empty());
        }
        assert!(scopes.contains(&LockScopeKind::GlobalSidequestRegistry));
        assert!(scopes.contains(&LockScopeKind::ConfigFile));
        assert!(scopes.contains(&LockScopeKind::Worktree));
        assert!(scopes.contains(&LockScopeKind::RepoShelves));
        assert!(scopes.contains(&LockScopeKind::RepoResolutionCache));
        assert!(scopes.contains(&LockScopeKind::RepoRef));
        assert!(scopes.contains(&LockScopeKind::RepoUndoHistory));
        assert!(scopes.contains(&LockScopeKind::HooksDir));
        assert!(scopes.contains(&LockScopeKind::GitIndex));
    }

    #[test]
    fn lock_resources_scope_narrowly_and_sort_deterministically() {
        let root = test_root("resource-matrix");
        let profile = root.join("profile");
        let workspace = root.join("repo").join(".sd");
        let config_a = workspace.join("config.json");
        let config_b = workspace.join("other.json");

        let registry = LockResource::global_sidequest_registry(&profile);
        let canonical_root = fs::canonicalize(&root).required("canonical root");
        assert_eq!(
            registry.lock_file(),
            canonical_root.join("profile").join("sidequests.json.lock")
        );

        let cfg_a = LockResource::config_file(&config_a);
        let cfg_b = LockResource::config_file(&config_b);
        assert_eq!(
            cfg_a.lock_file(),
            canonical_root
                .join("repo")
                .join(".sd")
                .join("config.json.lock")
        );
        assert_ne!(cfg_a.lock_file(), cfg_b.lock_file());

        let cwd = std::env::current_dir().required("current dir");
        let relative_missing = PathBuf::from("nonexistent-soda-lock-rel").join("config.json");
        let absolute_missing = cwd.join(&relative_missing);
        assert_eq!(
            LockResource::config_file(&relative_missing),
            LockResource::config_file(&absolute_missing)
        );

        let worktree = LockResource::worktree(&workspace, "main");
        let shelves = LockResource::repo_shelves(&workspace);
        let resolution_cache = LockResource::repo_resolution_cache(&workspace);
        let ref_main = LockResource::repo_ref(&workspace, "refs/heads/main");
        let ref_feat = LockResource::repo_ref(&workspace, "refs/heads/feature");
        assert_ne!(ref_main.lock_file(), ref_feat.lock_file());
        assert_ne!(worktree.lock_file(), shelves.lock_file());
        assert_ne!(worktree.lock_file(), resolution_cache.lock_file());

        let ordered = order_unique_resources(&[
            ref_main.clone(),
            resolution_cache.clone(),
            shelves.clone(),
            worktree.clone(),
            worktree.clone(),
            cfg_a.clone(),
            registry.clone(),
        ]);
        assert_eq!(
            ordered.iter().map(LockResource::scope).collect::<Vec<_>>(),
            vec![
                LockScopeKind::GlobalSidequestRegistry,
                LockScopeKind::ConfigFile,
                LockScopeKind::Worktree,
                LockScopeKind::RepoShelves,
                LockScopeKind::RepoResolutionCache,
                LockScopeKind::RepoRef,
            ]
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn lock_set_acquires_in_canonical_order_and_unwinds_on_contention() {
        let root = test_root("lock-set");
        let workspace = root.join(".sd");
        let worktree = LockResource::worktree(&workspace, "main");
        let shelves = LockResource::repo_shelves(&workspace);

        let mut held_shelves =
            LockGuard::acquire_resource(&shelves, fast_options()).required("hold shelves");
        let error = LockSet::acquire(&[shelves.clone(), worktree.clone()], fast_options())
            .required_err("expected shelves contention");
        assert!(matches!(error, LockError::Contended { .. }));

        // Worktree lock must have been unwound when shelves acquisition failed.
        let mut worktree_after = LockGuard::acquire_resource(&worktree, fast_options())
            .required("worktree should be free");
        worktree_after.release().required("release worktree");
        held_shelves.release().required("release shelves");

        let mut set = LockSet::acquire(&[shelves, worktree], fast_options()).required("lock set");
        assert_eq!(set.len(), 2);
        set.release().required("release lock set");
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn lock_owner_record_captures_live_process_identity_and_formats_summary() {
        let root = test_root("owner-record");
        let resource = LockResource::worktree(root.join(".sd"), "main");
        let owner = LockOwnerRecord::current(&resource, "tok-1");
        assert_eq!(owner.schema_version, LOCK_OWNER_SCHEMA_VERSION);
        assert_eq!(owner.pid, std::process::id());
        assert!(owner.process_start_secs.is_some());
        assert_eq!(owner.scope, LockScopeKind::Worktree);
        assert_eq!(owner.resource, "worktree:main");
        assert!(!owner.host.is_empty());
        assert!(!owner.command.is_empty());

        let summary = owner.format_summary(owner.acquired_at_ms.saturating_add(4_500));
        assert!(summary.contains(&format!("pid={}", owner.pid)));
        assert!(summary.contains(&format!("cmd=\"{}\"", owner.command)));
        assert!(summary.contains("resource=worktree:main"));
        assert!(summary.contains("age=4s"));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn git_lock_ownership_classifies_live_dead_reused_host_mismatch_and_foreign() {
        let root = test_root("git-lock-owner");
        let lock_path = root.join("index.lock");
        fs::write(&lock_path, b"lock").required("seed index.lock");

        // No sidecar => Foreign.
        assert_eq!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::Foreign
        );

        // Live Soda owner => SodaLive, never reclaimed.
        let live = write_git_lock_owner(&lock_path).required("write live git lock owner");
        assert!(matches!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::SodaLive(record) if record.pid == live.pid
        ));
        assert!(reclaim_dead_soda_git_lock(&lock_path)
            .required("live lock not reclaimed")
            .is_none());
        assert!(lock_path.is_file());

        // Host mismatch => HostMismatch, never reclaimed.
        let mut remote = live.clone();
        remote.host = "other-host-xyz.invalid".to_owned();
        fs::write(
            git_lock_owner_path(&lock_path),
            serde_json::to_vec_pretty(&remote).required("serialize remote owner"),
        )
        .required("write remote owner");
        assert!(matches!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::HostMismatch(_)
        ));
        assert!(format_git_lock_diagnostic(&lock_path).contains("another host"));
        assert!(reclaim_dead_soda_git_lock(&lock_path)
            .required("remote lock not reclaimed")
            .is_none());
        assert!(lock_path.is_file());

        // PID reuse (same live PID, wrong process_start_secs) => SodaDead and reclaimable.
        let mut reused = live.clone();
        reused.process_start_secs = Some(live.process_start_secs.unwrap_or(0).saturating_add(999));
        fs::write(
            git_lock_owner_path(&lock_path),
            serde_json::to_vec_pretty(&reused).required("serialize reused owner"),
        )
        .required("write reused owner");
        assert!(matches!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::SodaDead(_)
        ));
        let reclaimed = reclaim_dead_soda_git_lock(&lock_path)
            .required("reclaim reused-pid lock")
            .required("expected reclaimed owner");
        assert_eq!(reclaimed.token, reused.token);
        assert!(!lock_path.exists());
        assert!(!git_lock_owner_path(&lock_path).exists());

        // Rebooted host (different boot_time_secs) => SodaDead and reclaimable.
        fs::write(&lock_path, b"lock-after-reboot").required("reseed index.lock");
        let mut rebooted = live;
        rebooted.boot_time_secs = rebooted.boot_time_secs.saturating_sub(3600);
        rebooted.lock_file_id = Some(lock_file_identity(&lock_path).required("reboot file id"));
        fs::write(
            git_lock_owner_path(&lock_path),
            serde_json::to_vec_pretty(&rebooted).required("serialize rebooted owner"),
        )
        .required("write rebooted owner");
        assert!(matches!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::SodaDead(_)
        ));
        assert!(reclaim_dead_soda_git_lock(&lock_path)
            .required("reclaim rebooted lock")
            .is_some());
        assert!(!lock_path.exists());
        assert!(!git_lock_owner_path(&lock_path).exists());

        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn concurrent_git_index_reclaim_has_single_winner_and_preserves_live_lock() {
        use std::sync::{Arc, Barrier};

        let root = test_root("git-lock-concurrent-reclaim");
        let lock_path = root.join("index.lock");
        fs::write(&lock_path, b"dead soda lock").required("seed dead index.lock");
        let mut dead = LockOwnerRecord::current(&LockResource::git_index(&root), "dead-token");
        dead.pid = u32::MAX;
        dead.boot_time_secs = 1;
        dead.lock_file_id = Some(lock_file_identity(&lock_path).required("dead lock file id"));
        fs::write(
            git_lock_owner_path(&lock_path),
            serde_json::to_vec_pretty(&dead).required("serialize dead owner"),
        )
        .required("write dead owner");

        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let barrier = Arc::clone(&barrier);
            let path = lock_path.clone();
            handles.push(thread::spawn(move || {
                barrier.wait();
                acquire_git_index_lock(&path)
            }));
        }

        let mut winners = Vec::new();
        let mut locked_losers = 0usize;
        for handle in handles {
            match handle.join().required("join reclaimer thread") {
                Ok((file, owner)) => winners.push((file, owner)),
                Err(GitIndexAcquireError::Locked(_)) => locked_losers += 1,
                Err(GitIndexAcquireError::Io { path, source }) => {
                    panic!("unexpected IO error at {}: {source}", path.display());
                }
            }
        }

        assert_eq!(
            winners.len(),
            1,
            "exactly one concurrent reclaimer must win"
        );
        assert_eq!(
            locked_losers,
            threads - 1,
            "all losing reclaimers must fail closed"
        );

        let (winner_file, winner_owner) = winners.remove(0);
        assert!(
            lock_path.is_file(),
            "losers must never delete the winner's live replacement index.lock"
        );
        let on_disk = read_owner_record(&git_lock_owner_path(&lock_path))
            .required("winner owner sidecar must remain intact");
        assert_eq!(on_disk.token, winner_owner.token);

        drop(winner_file);
        let _ = fs::remove_file(&lock_path);
        release_git_lock_owner(&lock_path, &winner_owner.token);
        assert!(!git_lock_owner_path(&lock_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn direct_process_start_time_matches_sysinfo_for_current_process() {
        let pid = std::process::id();
        let fast = process_start_time_secs(pid).required("current process start time");
        let mut system = System::new();
        let process_id = Pid::from_u32(pid);
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[process_id]),
            true,
            ProcessRefreshKind::nothing(),
        );
        let sysinfo_start = system
            .process(process_id)
            .required("sysinfo current process")
            .start_time();
        assert_eq!(fast, sysinfo_start);
        assert!(is_process_alive(pid));
        assert!(!is_process_alive(0));
    }

    #[test]
    fn stale_soda_sidecar_does_not_unlink_fresh_foreign_git_index_lock() {
        let root = test_root("git-lock-foreign-replacement");
        let lock_path = root.join("index.lock");

        // Soda creates index.lock, writes owner sidecar, then disappears leaving
        // a dead sidecar behind.
        fs::write(&lock_path, b"old-soda-lock").required("seed old soda index.lock");
        let mut dead = write_git_lock_owner(&lock_path).required("write old soda owner");
        dead.pid = u32::MAX;
        dead.boot_time_secs = 1;
        fs::write(
            git_lock_owner_path(&lock_path),
            serde_json::to_vec_pretty(&dead).required("serialize dead owner"),
        )
        .required("write dead owner");

        // Old lock is gone; raw Git creates a fresh index.lock at the same path.
        fs::remove_file(&lock_path).required("remove old soda lock");
        fs::write(&lock_path, b"raw-git-live-lock").required("seed foreign index.lock");

        assert_eq!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::Foreign,
            "stale sidecar for a different file instance must classify as Foreign"
        );
        assert!(
            reclaim_dead_soda_git_lock(&lock_path)
                .required("reclaim check")
                .is_none(),
            "stale sidecar must never reclaim a foreign replacement index.lock"
        );
        assert_eq!(
            fs::read(&lock_path).required("read foreign index.lock"),
            b"raw-git-live-lock"
        );
        assert!(
            matches!(
                acquire_git_index_lock(&lock_path),
                Err(GitIndexAcquireError::Locked(_))
            ),
            "acquire must fail closed against foreign replacement index.lock"
        );
        assert_eq!(
            fs::read(&lock_path).required("read foreign index.lock after acquire"),
            b"raw-git-live-lock"
        );

        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn dead_soda_sidecar_without_file_identity_fails_closed() {
        let root = test_root("git-lock-missing-file-id");
        let lock_path = root.join("index.lock");
        fs::write(&lock_path, b"foreign-git-lock").required("seed index.lock");

        // Sidecar has dead PID but no lock file identity proof.
        let mut dead = LockOwnerRecord::current(&LockResource::git_index(&root), "no-id-token");
        dead.pid = u32::MAX;
        dead.boot_time_secs = 1;
        fs::write(
            git_lock_owner_path(&lock_path),
            serde_json::to_vec_pretty(&dead).required("serialize dead owner"),
        )
        .required("write dead owner");

        assert_eq!(
            classify_git_lock_owner(&lock_path),
            GitLockOwnership::Foreign,
            "owner sidecar without file identity must fail closed as Foreign"
        );
        assert!(
            reclaim_dead_soda_git_lock(&lock_path)
                .required("reclaim check")
                .is_none(),
            "owner sidecar without file identity must not unlink index.lock"
        );
        assert_eq!(
            fs::read(&lock_path).required("read surviving index.lock"),
            b"foreign-git-lock"
        );

        fs::remove_dir_all(root).required("cleanup");
    }
}
