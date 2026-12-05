use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
#[cfg(windows)]
use soda_windows::process::{query_process, ProcessQuery};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub const LOCK_OWNER_SCHEMA_VERSION: u32 = 1;
pub const LOCK_STALE_MS: u64 = 30_000;
pub const SUBMIT_LOCK_STALE_MS: u64 = 120_000;
pub const LOCK_ACQUISITION_RETRIES: u32 = 50;
pub const LOCK_RETRY_BACKOFF_FACTOR: f64 = 1.2;
pub const LOCK_RETRY_MIN_MS: u64 = 20;
pub const LOCK_RETRY_MAX_MS: u64 = 200;

struct InProcessLockTable {
    held: Mutex<HashSet<String>>,
    released: Condvar,
}

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);
static HELD_LOCKS: OnceLock<InProcessLockTable> = OnceLock::new();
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

fn held_locks() -> &'static InProcessLockTable {
    HELD_LOCKS.get_or_init(|| InProcessLockTable {
        held: Mutex::new(HashSet::new()),
        released: Condvar::new(),
    })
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

/// Snapshot of a reference lock captured under one pinned handle.
pub struct ReferenceLockSnapshot {
    pub metadata: fs::Metadata,
    pub file_id: LockFileIdentity,
    pub ownership: GitLockOwnership,
}

fn classify_pinned_git_lock_owner(
    pinned_lock_path: &Path,
    metadata: &fs::Metadata,
    file_id: &LockFileIdentity,
) -> GitLockOwnership {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return GitLockOwnership::Foreign;
    }
    let owner_path = git_lock_owner_path(pinned_lock_path);
    let Some(owner) = read_owner_record(&owner_path) else {
        return GitLockOwnership::Foreign;
    };
    classify_git_lock_owner_record(owner, file_id)
}

/// Captures reference-lock metadata, identity, and owner classification from the same pinned handle.
pub fn reference_lock_snapshot(
    anchor_dir: &Path,
    relative_lock: &Path,
) -> io::Result<ReferenceLockSnapshot> {
    #[cfg(windows)]
    {
        let handle =
            soda_windows::file_id::open_reference_lock_no_follow(anchor_dir, relative_lock)?;
        let leaf_name = relative_lock.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "reference lock relative path has no file name",
            )
        })?;
        let file = handle.file();
        let metadata = file.metadata()?;
        let file_id = lock_file_identity_from_file(file)?;
        // INVARIANT: Classify the sidecar through the resolved physical parent while ancestors stay pinned.
        let pinned_lock_path = handle.parent_final_path().join(leaf_name);
        let ownership = classify_pinned_git_lock_owner(&pinned_lock_path, &metadata, &file_id);
        Ok(ReferenceLockSnapshot {
            metadata,
            file_id,
            ownership,
        })
    }
    #[cfg(not(windows))]
    {
        let lock_path = anchor_dir.join(relative_lock);
        let metadata = fs::symlink_metadata(&lock_path)?;
        let file_id = lock_file_identity(&lock_path)?;
        let ownership = classify_pinned_git_lock_owner(&lock_path, &metadata, &file_id);
        Ok(ReferenceLockSnapshot {
            metadata,
            file_id,
            ownership,
        })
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
    let Ok(metadata) = fs::symlink_metadata(lock_path) else {
        return GitLockOwnership::Foreign;
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return GitLockOwnership::Foreign;
    }
    let Ok(actual_file_id) = lock_file_identity(lock_path) else {
        return GitLockOwnership::Foreign;
    };
    classify_git_lock_owner_record(owner, &actual_file_id)
}

fn classify_git_lock_owner_record(
    owner: LockOwnerRecord,
    actual_file_id: &LockFileIdentity,
) -> GitLockOwnership {
    if owner.lock_file_id.as_ref() != Some(actual_file_id) {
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

/// Reclaims only an expired empty reference lock pinned without an open owner.
#[cfg(windows)]
pub fn reclaim_stale_reference_lock(
    anchor_dir: &Path,
    relative_lock: &Path,
    expected: &LockFileIdentity,
    expected_modified: SystemTime,
    stale_after: Duration,
) -> io::Result<bool> {
    let expected = soda_windows::file_id::WindowsFileIdentity {
        volume_serial: expected.device_id,
        file_id: expected.file_id.clone(),
    };
    let Some(handle) = soda_windows::file_id::open_exclusive_if_identity_matches(
        anchor_dir,
        relative_lock,
        &expected,
    )?
    else {
        return Ok(false);
    };
    let leaf_name = relative_lock.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "reference lock relative path has no file name",
        )
    })?;
    let pinned_lock_path = handle.parent_final_path().join(leaf_name);
    let file = handle.file();
    let metadata = file.metadata()?;
    let modified = metadata.modified()?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() != 0
        || modified != expected_modified
        || !SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age >= stale_after)
    {
        return Ok(false);
    }
    let file_id = lock_file_identity_from_file(file)?;
    let owner_path = git_lock_owner_path(&pinned_lock_path);
    let owner = read_owner_record(&owner_path);
    let dead_owner = match owner.map(|owner| classify_git_lock_owner_record(owner, &file_id)) {
        Some(GitLockOwnership::SodaLive(_) | GitLockOwnership::HostMismatch(_)) => {
            return Ok(false)
        }
        Some(GitLockOwnership::SodaDead(owner)) => Some(owner),
        Some(GitLockOwnership::Foreign) | None => None,
    };
    if !soda_windows::file_id::delete_open_file(file)? {
        return Ok(false);
    }
    // INVARIANT: Keep the exclusive reference handle until its old owner metadata is removed.
    if let Some(owner) = dead_owner {
        if read_owner_record(&owner_path).is_some_and(|current| current.token == owner.token) {
            fs::remove_file(&owner_path)?;
        }
    }
    Ok(true)
}

#[cfg(not(windows))]
pub fn reclaim_stale_reference_lock(
    _anchor_dir: &Path,
    _relative_lock: &Path,
    _expected: &LockFileIdentity,
    _expected_modified: SystemTime,
    _stale_after: Duration,
) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot verify that an anonymous reference lock has no open owner on this platform",
    ))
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
        .held
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    held.insert(key.to_owned())
}

fn wait_for_in_process_lock(key: &str, timeout: Duration) -> bool {
    let table = held_locks();
    let guard = table
        .held
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (mut guard, _) = table
        .released
        .wait_timeout_while(guard, timeout, |held| held.contains(key))
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.insert(key.to_owned())
}

fn wait_backoff(timeout: Duration) {
    if timeout.is_zero() {
        return;
    }
    static BACKOFF_WAIT: OnceLock<(Mutex<()>, Condvar)> = OnceLock::new();
    let (mutex, condvar) = BACKOFF_WAIT.get_or_init(|| (Mutex::new(()), Condvar::new()));
    let deadline = std::time::Instant::now() + timeout;
    let mut guard = mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
        if remaining.is_zero() {
            break;
        }
        let (next, result) = condvar
            .wait_timeout(guard, remaining)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard = next;
        if result.timed_out() {
            break;
        }
    }
}

fn release_in_process_lock(key: &str) {
    let table = held_locks();
    let mut held = table
        .held
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if held.remove(key) {
        table.released.notify_all();
    }
}

fn is_in_process_lock_held(key: &str) -> bool {
    let held = held_locks()
        .held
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
    #[cfg(windows)]
    match query_process(pid) {
        ProcessQuery::Alive { start_time_secs } => return Some(start_time_secs),
        ProcessQuery::NotRunning => return None,
        ProcessQuery::Fallback => {}
    }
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
                if !wait_for_in_process_lock(&lock_key, retry_delay(&options, retries)) {
                    retries += 1;
                    continue;
                }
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
                    wait_backoff(retry_delay(&options, retries));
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
mod tests;
