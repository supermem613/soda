use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

mod auto_discover;
pub(crate) use auto_discover::{
    reconcile_auto_discovered_files, reconcile_auto_discovered_files_scoped,
    reconcile_auto_discovered_files_scoped_with_lock, reconcile_auto_discovered_files_with_lock,
    reconcile_auto_discovered_submit_files,
};

#[cfg(test)]
thread_local! {
    static FAIL_METADATA_RENAME_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};
use uuid::Uuid;

use crate::git_engine::{GitErrorDetails, GitRepository, GitRepositoryError};
use crate::locks::{self, GuardedError, LockError, LockReleaseError};
use crate::sidecar::{self, SidecarError};
use crate::workspace_paths::{paths_equal, WorkspacePaths};
use crate::workspace_store::WorkspaceStore;

const REPO_ID_FILE: &str = "repo-id";
/// Version 2 stores undo data as recovery images. An older sd refuses this version before it
/// changes anything, which a new version in the undo history file does not achieve.
pub(crate) const META_VERSION: u8 = 2;
const SIDEQUESTS_VERSION: u64 = 2;

#[derive(Debug)]
pub struct FilesystemError {
    pub operation: String,
    pub path: PathBuf,
    pub source: io::Error,
}

impl fmt::Display for FilesystemError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "could not {} {}: {}",
            self.operation,
            self.path.display(),
            self.source
        )
    }
}

impl std::error::Error for FilesystemError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

#[derive(Debug)]
pub enum MetadataError {
    Read {
        path: PathBuf,
        source: io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    Serialize {
        path: PathBuf,
        source: serde_json::Error,
    },
    UnsupportedVersion {
        path: PathBuf,
        found: u8,
    },
    Incomplete {
        path: PathBuf,
        field: &'static str,
    },
    IdentityMismatch {
        path: PathBuf,
        metadata_identity: String,
        identity: String,
    },
    Rename {
        path: PathBuf,
        temporary_path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for MetadataError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read metadata {}: {source}",
                    path.display()
                )
            }
            Self::Parse { path, source } => {
                write!(
                    formatter,
                    "could not parse metadata {}: {source}",
                    path.display()
                )
            }
            Self::Serialize { path, source } => {
                write!(
                    formatter,
                    "could not serialize metadata {}: {source}",
                    path.display()
                )
            }
            Self::UnsupportedVersion { found, .. } => {
                formatter.write_str(&FormatMismatch { found: *found }.error())
            }
            Self::Incomplete { path, field } => {
                write!(
                    formatter,
                    "metadata {} is missing a non-empty {field}",
                    path.display()
                )
            }
            Self::IdentityMismatch {
                path,
                metadata_identity,
                identity,
            } => {
                write!(
                    formatter,
                    "metadata {} has repository identity {metadata_identity}, expected {identity}",
                    path.display()
                )
            }
            Self::Rename {
                path,
                temporary_path,
                source,
            } => write!(
                formatter,
                "could not replace metadata {} from {}: {source}",
                path.display(),
                temporary_path.display()
            ),
        }
    }
}

impl std::error::Error for MetadataError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::Serialize { source, .. } => Some(source),
            Self::UnsupportedVersion { .. } => None,
            Self::Incomplete { .. } | Self::IdentityMismatch { .. } => None,
            Self::Rename { source, .. } => Some(source),
        }
    }
}

#[derive(Debug)]
pub enum IdentityError {
    Read { path: PathBuf, source: io::Error },
    Write { path: PathBuf, source: io::Error },
    RaceLost { path: PathBuf },
}

impl fmt::Display for IdentityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read repository identity {}: {source}",
                    path.display()
                )
            }
            Self::Write { path, source } => write!(
                formatter,
                "could not write repository identity {}: {source}",
                path.display()
            ),
            Self::RaceLost { path } => write!(
                formatter,
                "repository identity creation raced without a readable identity at {}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for IdentityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Write { source, .. } => Some(source),
            Self::RaceLost { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct StaleWorkspaceError {
    pub workspace_dir: PathBuf,
    pub missing: &'static str,
}

impl fmt::Display for StaleWorkspaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "workspace {} is missing its {}",
            self.workspace_dir.display(),
            self.missing
        )
    }
}

impl std::error::Error for StaleWorkspaceError {}

#[derive(Debug)]
pub enum WorkspaceConfigError {
    Sidecar(SidecarError),
    MissingProfileDir { path: PathBuf },
    InvalidProfileDir { path: PathBuf, reason: &'static str },
}

impl fmt::Display for WorkspaceConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sidecar(error) => error.fmt(formatter),
            Self::MissingProfileDir { path } => write!(
                formatter,
                "workspace configuration {} is missing profileDir",
                path.display()
            ),
            Self::InvalidProfileDir { path, reason } => write!(
                formatter,
                "workspace configuration {} has an invalid profileDir: {reason}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for WorkspaceConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sidecar(error) => Some(error),
            Self::MissingProfileDir { .. } | Self::InvalidProfileDir { .. } => None,
        }
    }
}

impl From<SidecarError> for WorkspaceConfigError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

#[derive(Debug)]
pub enum SidequestRegistryError {
    LockAcquire(LockError),
    LockRelease(LockReleaseError),
    LockCompromised(LockError),
    Sidecar(SidecarError),
    UnsupportedVersion { path: PathBuf, found: u64 },
    Invalid { path: PathBuf, reason: String },
}

impl fmt::Display for SidequestRegistryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LockAcquire(error) => error.fmt(formatter),
            Self::LockRelease(error) => error.fmt(formatter),
            Self::LockCompromised(error) => error.fmt(formatter),
            Self::Sidecar(error) => error.fmt(formatter),
            Self::UnsupportedVersion { path, found } => write!(
                formatter,
                "unsupported sidequest registry version {found} at {}",
                path.display()
            ),
            Self::Invalid { path, reason } => write!(
                formatter,
                "invalid sidequest registry {}: {reason}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for SidequestRegistryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::LockAcquire(error) | Self::LockCompromised(error) => Some(error),
            Self::LockRelease(error) => Some(error),
            Self::Sidecar(error) => Some(error),
            Self::UnsupportedVersion { .. } | Self::Invalid { .. } => None,
        }
    }
}

#[derive(Debug)]
pub enum WorkspaceInitError {
    Discovery(GitRepositoryError),
    Filesystem(FilesystemError),
    Metadata(MetadataError),
    Identity(IdentityError),
    StaleWorkspace(StaleWorkspaceError),
    Configuration(WorkspaceConfigError),
    SidequestRegistry(SidequestRegistryError),
    Reconcile(String),
    Undo(String),
    Recovery(String),
}

impl fmt::Display for WorkspaceInitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discovery(error) => write!(formatter, "repository discovery failed: {error}"),
            Self::Filesystem(error) => error.fmt(formatter),
            Self::Metadata(error) => error.fmt(formatter),
            Self::Identity(error) => error.fmt(formatter),
            Self::StaleWorkspace(error) => error.fmt(formatter),
            Self::Configuration(error) => error.fmt(formatter),
            Self::SidequestRegistry(error) => error.fmt(formatter),
            Self::Reconcile(error) => formatter.write_str(error),
            Self::Undo(error) => formatter.write_str(error),
            Self::Recovery(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for WorkspaceInitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Discovery(error) => Some(error),
            Self::Filesystem(error) => Some(error),
            Self::Metadata(error) => Some(error),
            Self::Identity(error) => Some(error),
            Self::StaleWorkspace(error) => Some(error),
            Self::Configuration(error) => Some(error),
            Self::SidequestRegistry(error) => Some(error),
            Self::Reconcile(_) | Self::Undo(_) | Self::Recovery(_) => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RepoMeta {
    pub version: u8,
    #[serde(rename = "repoId")]
    pub repo_id: String,
    #[serde(rename = "repoPath")]
    pub repo_path: String,
    #[serde(rename = "originUrl")]
    pub origin_url: Option<String>,
    #[serde(rename = "firstCommitSha")]
    pub first_commit_sha: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "lastUsed")]
    pub last_used: String,
    #[serde(rename = "clonePrefix")]
    pub clone_prefix: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepoIdentity(String);

impl RepoIdentity {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

pub(crate) fn same_repo_identity(left: &str, right: &str) -> bool {
    let left_uuid = left.strip_prefix("repo:").unwrap_or(left);
    let right_uuid = right.strip_prefix("repo:").unwrap_or(right);
    match (Uuid::parse_str(left_uuid), Uuid::parse_str(right_uuid)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

impl AsRef<str> for RepoIdentity {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for RepoIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub fn initialize(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<RepoMeta, WorkspaceInitError> {
    initialize_with_refresh(repo_root, timestamp, true)
}

pub(crate) fn initialize_for_repository(
    repository: &GitRepository,
    repo_root: &Path,
    timestamp: impl Into<String>,
) -> Result<RepoMeta, WorkspaceInitError> {
    initialize_with_repository(repository, repo_root, timestamp.into(), true)
}

fn initialize_with_refresh(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
    refresh_root: bool,
) -> Result<RepoMeta, WorkspaceInitError> {
    let repo_root = repo_root.as_ref();
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    initialize_with_repository(&repository, repo_root, timestamp.into(), refresh_root)
}

fn initialize_with_repository(
    repository: &GitRepository,
    repo_root: &Path,
    timestamp: String,
    refresh_root: bool,
) -> Result<RepoMeta, WorkspaceInitError> {
    let paths = paths_for_repository(repository)?;
    ensure_workspace_excluded(repository)?;
    ensure_identity_at(&paths)?;

    let existing_metadata = read_meta_at(&paths)?;
    if existing_metadata.is_none() && has_version_1_undo(&paths) {
        return Err(WorkspaceInitError::Metadata(
            MetadataError::UnsupportedVersion {
                path: paths.meta_path(),
                found: 1,
            },
        ));
    }
    let first_commit = if refresh_root
        || existing_metadata
            .as_ref()
            .and_then(|metadata| metadata.first_commit_sha.as_ref())
            .is_none()
    {
        match repository.first_commit() {
            Ok(commit) => commit,
            Err(GitRepositoryError::Reference(GitErrorDetails { code, .. }))
                if code == "UnbornHead" =>
            {
                None
            }

            Err(error) => return Err(WorkspaceInitError::Discovery(error)),
        }
    } else {
        None
    };
    let origin_url = repository
        .origin_url()
        .map_err(WorkspaceInitError::Discovery)?;
    let clone_prefix = existing_metadata
        .as_ref()
        .map(|metadata| metadata.clone_prefix.clone())
        .unwrap_or_else(|| clone_prefix(first_commit, repo_root));
    let worktree_name = worktree_name(repository)?;

    create_layout(&paths, &worktree_name)?;
    let main_root = main_worktree_root(repository, repo_root);
    let metadata = match existing_metadata {
        Some(existing) => {
            let mut updated = existing.clone();
            if !paths_equal(Path::new(&existing.repo_path), &main_root) {
                updated.repo_path = main_root.to_string_lossy().into_owned();
            }
            updated.origin_url = origin_url;
            if let Some(first_commit) = first_commit {
                updated.first_commit_sha = Some(first_commit.to_string());
            }
            if last_used_is_stale(&existing.last_used, &timestamp) {
                updated.last_used = timestamp;
            }
            if updated != existing {
                write_meta_at(&paths, &updated)?;
            }
            updated
        }
        None => {
            let metadata = RepoMeta {
                version: META_VERSION,
                repo_id: clone_prefix.clone(),
                repo_path: main_root.to_string_lossy().into_owned(),
                origin_url,
                first_commit_sha: first_commit.map(|commit| commit.to_string()),
                created_at: timestamp.clone(),
                last_used: timestamp,
                clone_prefix,
            };
            write_meta_at(&paths, &metadata)?;
            metadata
        }
    };

    Ok(metadata)
}

/// WHY: Each metadata write flushes to disk, about 12 ms. One update per day keeps the recency value
/// without that cost on every command. A value that is not epoch milliseconds always updates.
fn last_used_is_stale(recorded: &str, now: &str) -> bool {
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
    match (recorded.parse::<u64>(), now.parse::<u64>()) {
        (Ok(recorded), Ok(now)) => now.abs_diff(recorded) >= DAY_MS,
        _ => true,
    }
}

fn ensure_workspace_excluded(repository: &GitRepository) -> Result<(), WorkspaceInitError> {
    let _sample = crate::perf::sample("context:exclude-workspace");
    let path = repository
        .info()
        .common_git_dir
        .join("info")
        .join("exclude");
    let mut contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == io::ErrorKind::NotFound => String::new(),
        Err(source) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "read Git exclude file".to_owned(),
                path,
                source,
            }));
        }
    };
    if contents.lines().any(|line| line.trim() == "/.sd/") {
        return Ok(());
    }
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    contents.push_str("/.sd/\n");
    if let Some(parent) = path.parent() {
        create_directory(parent)?;
    }
    fs::write(&path, contents).map_err(|source| {
        WorkspaceInitError::Filesystem(FilesystemError {
            operation: "write Git exclude file".to_owned(),
            path,
            source,
        })
    })
}

pub fn initialize_workspace(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<RepoMeta, WorkspaceInitError> {
    let _sample = crate::perf::sample("context:initialize-repository");
    initialize(repo_root, timestamp)
}

pub fn initialize_or_adopt(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<RepoMeta, WorkspaceInitError> {
    initialize(repo_root, timestamp)
}

pub struct WorkspaceContext {
    pub repository: GitRepository,
    pub repo_root: PathBuf,
    pub store: WorkspaceStore,
    pub worktree: String,
    pub profile_dir: Result<Option<PathBuf>, WorkspaceConfigError>,
}

pub fn cli_workspace(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    cli_workspace_impl(repo_root, timestamp)
}

pub(crate) fn readonly_workspace(
    repo_root: impl AsRef<Path>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let context = review_workspace(repo_root)?;
    reject_unfinished_restore(recover_workspace_transactions(&context.store)?)?;
    reject_incomplete_transactions(&context)?;
    Ok(context)
}

// Listing review sources must not settle transactions or write to the caller.
pub(crate) fn review_workspace(
    repo_root: impl AsRef<Path>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let repo_root = repository.info().worktree.clone().ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "MissingWorktree".to_owned(),
            message: "the current repository has no worktree".to_owned(),
        }))
    })?;
    let paths = paths_for_repository(&repository)?;
    read_identity_at(&paths)?.ok_or_else(|| stale_workspace(&paths))?;
    let worktree = worktree_name(&repository)?;
    let store = WorkspaceStore::new(paths, &worktree).with_repository(&repo_root);
    let profile_dir = read_optional_profile_dir(store.workspace_root());
    Ok(WorkspaceContext {
        repository,
        repo_root,
        store,
        worktree,
        profile_dir,
    })
}

pub fn cli_workspace_for_transaction_recovery(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    cli_workspace_impl(repo_root, timestamp)
}

pub fn cli_workspace_with_transaction_barrier(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let context = cli_workspace_impl(repo_root, timestamp)?;
    reject_incomplete_transactions(&context)?;
    Ok(context)
}

pub(crate) fn cli_workspace_from_repository_with_transaction_barrier(
    repository: GitRepository,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let context = cli_workspace_from_repository(repository, timestamp)?;
    reject_incomplete_transactions(&context)?;
    Ok(context)
}

/// Opens the workspace for undo and redo. They alone may run while a restore is unfinished.
pub(crate) fn cli_workspace_for_history_move(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<(WorkspaceContext, Option<crate::undo::RestoreRecord>), WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let (context, unfinished) = open_cli_workspace(repository, timestamp)?;
    reject_incomplete_transactions(&context)?;
    Ok((context, unfinished))
}

pub fn transaction_barrier(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<(), WorkspaceInitError> {
    let _sample = crate::perf::sample("runtime:recover");
    cli_workspace_with_transaction_barrier(repo_root, timestamp).map(|_| ())
}

pub fn workspace_paths_for_repo_domain(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<WorkspacePaths, WorkspaceInitError> {
    let timestamp = timestamp.into();
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let repo_root = repository.info().worktree.clone().ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "MissingWorktree".to_owned(),
            message: "the current repository has no worktree".to_owned(),
        }))
    })?;
    initialize_with_repository(&repository, &repo_root, timestamp, false)?;
    let paths = paths_for_repository(&repository)?;
    let _identity = read_identity_at(&paths)?.ok_or_else(|| stale_workspace(&paths))?;
    Ok(paths)
}

fn cli_workspace_impl(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    cli_workspace_from_repository(repository, timestamp)
}

pub(crate) fn cli_workspace_from_repository(
    repository: GitRepository,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let (context, unfinished) = open_cli_workspace(repository, timestamp)?;
    reject_unfinished_restore(unfinished)?;
    Ok(context)
}

fn reject_unfinished_restore(
    unfinished: Option<crate::undo::RestoreRecord>,
) -> Result<(), WorkspaceInitError> {
    match unfinished {
        Some(record) => Err(WorkspaceInitError::Recovery(record.refusal())),
        None => Ok(()),
    }
}

fn open_cli_workspace(
    repository: GitRepository,
    timestamp: impl Into<String>,
) -> Result<(WorkspaceContext, Option<crate::undo::RestoreRecord>), WorkspaceInitError> {
    let timestamp = timestamp.into();
    let repo_root = repository.info().worktree.clone().ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "MissingWorktree".to_owned(),
            message: "the current repository has no worktree".to_owned(),
        }))
    })?;
    let mut phases = crate::perf::Steps::start("context:initialize");
    initialize_with_repository(&repository, &repo_root, timestamp.clone(), false)?;
    phases.next("context:identity");
    let paths = paths_for_repository(&repository)?;
    let identity = read_identity_at(&paths)?.ok_or_else(|| stale_workspace(&paths))?;
    let worktree = worktree_name(&repository)?;
    let store = WorkspaceStore::new(paths, &worktree).with_repository(&repo_root);
    let profile_dir = read_optional_profile_dir(store.workspace_root());
    phases.next("context:sidequest-registry");
    if let Ok(Some(profile_dir)) = profile_dir.as_ref() {
        repair_profile_sidequest_identities(profile_dir, &identity)?;
    }
    phases.next("context:recover");
    let unfinished = recover_workspace_transactions(&store)?;
    let unsubmit_state = crate::transaction_markers::inspect_unsubmit_transaction(
        &store.unsubmit_transaction_path(),
    )
    .map_err(WorkspaceInitError::Reconcile)?;
    // A mixed state must not change the list of opened files.
    if unfinished.is_none()
        && matches!(
            unsubmit_state,
            crate::transaction_markers::UnsubmitTransactionState::Missing
                | crate::transaction_markers::UnsubmitTransactionState::Complete
        )
        && !WorkspacePaths::new(store.workspace_root())
            .merge_transaction_path(&worktree)
            .exists()
    {
        phases.next("context:reconcile-pending");
        // cli_workspace_from_repository discards the returned report, so skip
        // the unused worktree_status() observation pass here.
        store
            .reconcile_state_only(&repository, &timestamp)
            .map_err(|error| WorkspaceInitError::Reconcile(error.to_string()))?;
    }
    phases.next("context:git-interlock");
    crate::interlock::ensure_git_interlock_with_repository(&repository, &repo_root).map_err(
        |error| WorkspaceInitError::Reconcile(format!("could not repair git interlock: {error}")),
    )?;
    let context = WorkspaceContext {
        repository,
        repo_root,
        store,
        worktree,
        profile_dir,
    };
    Ok((context, unfinished))
}

fn repair_profile_sidequest_identities(
    profile_dir: &Path,
    current_identity: &RepoIdentity,
) -> Result<(), WorkspaceInitError> {
    repair_profile_sidequest_identities_with_options(
        profile_dir,
        current_identity,
        locks::LockOptions::default(),
    )
}

fn repair_profile_sidequest_identities_with_options(
    profile_dir: &Path,
    current_identity: &RepoIdentity,
    options: locks::LockOptions,
) -> Result<(), WorkspaceInitError> {
    let resource = locks::LockResource::global_sidequest_registry(profile_dir);
    let result = locks::run_guarded_resource(&resource, options, || {
        repair_profile_sidequest_identities_locked(profile_dir, current_identity)
    });
    match result {
        Ok(()) => Ok(()),
        Err(GuardedError::Acquire(error)) => Err(WorkspaceInitError::SidequestRegistry(
            SidequestRegistryError::LockAcquire(error),
        )),
        Err(GuardedError::Release(error)) => Err(WorkspaceInitError::SidequestRegistry(
            SidequestRegistryError::LockRelease(error),
        )),
        Err(GuardedError::Compromised(error)) => Err(WorkspaceInitError::SidequestRegistry(
            SidequestRegistryError::LockCompromised(error),
        )),
        Err(GuardedError::Operation(error)) => Err(WorkspaceInitError::SidequestRegistry(error)),
    }
}

fn repair_profile_sidequest_identities_locked(
    profile_dir: &Path,
    current_identity: &RepoIdentity,
) -> Result<(), SidequestRegistryError> {
    let path = profile_dir.join("sidequests.json");
    let (mut registry, existed) =
        sidecar::read_json_strict(&path, Value::Null).map_err(SidequestRegistryError::Sidecar)?;
    if !existed {
        return Ok(());
    }
    validate_sidequest_registry(&path, &registry)?;
    let original = registry.clone();

    let Some(sidequests) = registry
        .get_mut("sidequests")
        .and_then(Value::as_object_mut)
    else {
        return Err(SidequestRegistryError::Invalid {
            path: path.clone(),
            reason: "registry sidequests must be a JSON object".to_owned(),
        });
    };
    let names: Vec<String> = sidequests.keys().cloned().collect();
    for name in names {
        let Some(entry) = sidequests.get_mut(&name).and_then(Value::as_object_mut) else {
            continue;
        };
        let active = matches!(
            entry.get("state").and_then(Value::as_str),
            Some("active" | "finishing")
        );
        if !active || entry.contains_key("repoIdentity") {
            continue;
        }
        let Some(repo_root) = entry
            .get("repoRoot")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        else {
            continue;
        };
        let Ok(Some(entry_identity)) = read_repo_identity(repo_root) else {
            continue;
        };
        if same_repo_identity(entry_identity.as_str(), current_identity.as_str()) {
            entry.insert(
                "repoIdentity".to_owned(),
                Value::String(format!("repo:{}", entry_identity.as_str())),
            );
        }
    }

    if registry != original {
        sidecar::write_json_atomic(&path, &registry).map_err(SidequestRegistryError::Sidecar)?;
    }
    Ok(())
}

fn validate_sidequest_registry(
    path: &Path,
    registry: &Value,
) -> Result<(), SidequestRegistryError> {
    let object = registry
        .as_object()
        .ok_or_else(|| SidequestRegistryError::Invalid {
            path: path.to_path_buf(),
            reason: "registry must be a JSON object".to_owned(),
        })?;
    if let Some(version_value) = object.get("version") {
        let version = version_value
            .as_u64()
            .ok_or_else(|| SidequestRegistryError::Invalid {
                path: path.to_path_buf(),
                reason: "registry version must be an integer".to_owned(),
            })?;
        if version != SIDEQUESTS_VERSION {
            return Err(SidequestRegistryError::UnsupportedVersion {
                path: path.to_path_buf(),
                found: version,
            });
        }
    }
    let sidequests = object
        .get("sidequests")
        .and_then(Value::as_object)
        .ok_or_else(|| SidequestRegistryError::Invalid {
            path: path.to_path_buf(),
            reason: "registry sidequests must be a JSON object".to_owned(),
        })?;
    for (name, entry) in sidequests {
        let Some(entry) = entry.as_object() else {
            return Err(SidequestRegistryError::Invalid {
                path: path.to_path_buf(),
                reason: format!("entry {name:?} must be a JSON object"),
            });
        };
        for field in ["state", "repoRoot", "repoIdentity"] {
            if entry.get(field).is_some_and(|value| !value.is_string()) {
                return Err(SidequestRegistryError::Invalid {
                    path: path.to_path_buf(),
                    reason: format!("entry {name:?} field {field} must be a string"),
                });
            }
        }
    }
    Ok(())
}

fn reject_incomplete_transactions(context: &WorkspaceContext) -> Result<(), WorkspaceInitError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let merge_path = paths.merge_transaction_path(&context.worktree);
    if merge_path.exists() {
        crate::transaction_markers::validate_merge_restart_transaction(
            &context.repository,
            paths.root(),
            &context.worktree,
        )
        .map_err(|error| {
            WorkspaceInitError::Recovery(format!("merge recovery evidence is invalid: {error}"))
        })?;
        return Err(WorkspaceInitError::Recovery(
            "a stream merge transaction is in progress; resolve it or run 'sd merge abort'"
                .to_owned(),
        ));
    }

    let unsubmit_path = paths.unsubmit_transaction_path(&context.worktree);
    if unsubmit_path.exists() {
        match crate::transaction_markers::validate_unsubmit_restart_transaction(
            &context.repository,
            &unsubmit_path,
        )
        .map_err(|error| {
            WorkspaceInitError::Recovery(format!("unsubmit recovery evidence is invalid: {error}"))
        })? {
            crate::transaction_markers::UnsubmitTransactionState::Active => {
                return Err(WorkspaceInitError::Recovery(
                    "an unsubmit transaction is in progress; resume it with 'sd unsubmit'"
                        .to_owned(),
                ));
            }
            crate::transaction_markers::UnsubmitTransactionState::Complete
            | crate::transaction_markers::UnsubmitTransactionState::Missing => {}
        }
    }
    Ok(())
}

/// Returns an undo or redo that must finish before any other change.
fn recover_workspace_transactions(
    store: &WorkspaceStore,
) -> Result<Option<crate::undo::RestoreRecord>, WorkspaceInitError> {
    crate::undo::settle_restore_record(store.undo_history_path(), store.undo_lock_path())
        .map_err(|error| WorkspaceInitError::Undo(format!("undo recovery failed: {error}")))
}

pub fn read_repo_identity(
    repo_root: impl AsRef<Path>,
) -> Result<Option<RepoIdentity>, WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let paths = paths_for_repository(&repository)?;
    read_identity_at(&paths)
}

pub fn try_repo_identity(
    repo_root: impl AsRef<Path>,
) -> Result<Option<RepoIdentity>, WorkspaceInitError> {
    read_repo_identity(repo_root)
}

pub(crate) fn try_repo_identity_for_repository(
    repository: &GitRepository,
) -> Result<Option<RepoIdentity>, WorkspaceInitError> {
    let paths = paths_for_repository(repository)?;
    read_identity_at(&paths)
}

pub fn repo_identity(repo_root: impl AsRef<Path>) -> Result<RepoIdentity, WorkspaceInitError> {
    read_repo_identity(repo_root)?.ok_or_else(|| {
        WorkspaceInitError::StaleWorkspace(StaleWorkspaceError {
            workspace_dir: PathBuf::new(),
            missing: REPO_ID_FILE,
        })
    })
}

pub(crate) fn repo_identity_for_repository(
    repository: &GitRepository,
) -> Result<RepoIdentity, WorkspaceInitError> {
    let paths = paths_for_repository(repository)?;
    read_identity_at(&paths)?.ok_or_else(|| {
        WorkspaceInitError::StaleWorkspace(StaleWorkspaceError {
            workspace_dir: PathBuf::new(),
            missing: REPO_ID_FILE,
        })
    })
}

pub fn ensure_repo_identity(
    repo_root: impl AsRef<Path>,
) -> Result<RepoIdentity, WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    ensure_repo_identity_for_repository(&repository)
}

pub(crate) fn ensure_repo_identity_for_repository(
    repository: &GitRepository,
) -> Result<RepoIdentity, WorkspaceInitError> {
    let paths = paths_for_repository(repository)?;
    ensure_identity_at(&paths)
}

pub fn read_identity(
    repo_root: impl AsRef<Path>,
) -> Result<Option<RepoIdentity>, WorkspaceInitError> {
    read_repo_identity(repo_root)
}

pub fn try_identity(
    repo_root: impl AsRef<Path>,
) -> Result<Option<RepoIdentity>, WorkspaceInitError> {
    try_repo_identity(repo_root)
}

pub fn ensure_identity(repo_root: impl AsRef<Path>) -> Result<RepoIdentity, WorkspaceInitError> {
    ensure_repo_identity(repo_root)
}

pub fn read_repo_meta(repo_root: impl AsRef<Path>) -> Result<Option<RepoMeta>, WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    read_repo_meta_for_repository(&repository)
}

pub(crate) fn read_repo_meta_for_repository(
    repository: &GitRepository,
) -> Result<Option<RepoMeta>, WorkspaceInitError> {
    let paths = paths_for_repository(repository)?;
    read_meta_at(&paths)
}

pub fn read_profile_dir(workspace_root: impl AsRef<Path>) -> Result<PathBuf, WorkspaceConfigError> {
    let config_path = workspace_root.as_ref().join("config.json");
    read_optional_profile_dir(workspace_root)?
        .ok_or(WorkspaceConfigError::MissingProfileDir { path: config_path })
}

pub fn read_optional_profile_dir(
    workspace_root: impl AsRef<Path>,
) -> Result<Option<PathBuf>, WorkspaceConfigError> {
    let config_path = workspace_root.as_ref().join("config.json");
    let (config, exists) = sidecar::read_json_strict(&config_path, Value::Null)?;
    if !exists {
        return Ok(None);
    }
    let Some(config) = config.as_object() else {
        return Err(WorkspaceConfigError::InvalidProfileDir {
            path: config_path,
            reason: "configuration must be a JSON object",
        });
    };
    let Some(value) = config.get("profileDir") else {
        return Ok(None);
    };
    let Some(value) = value.as_str() else {
        return Err(WorkspaceConfigError::InvalidProfileDir {
            path: config_path,
            reason: "value must be a string",
        });
    };
    let value = value.trim();
    if value.is_empty() {
        return Err(WorkspaceConfigError::InvalidProfileDir {
            path: config_path,
            reason: "value must be a non-empty path",
        });
    }
    if value.contains('\0') {
        return Err(WorkspaceConfigError::InvalidProfileDir {
            path: config_path,
            reason: "value must be a valid path",
        });
    }
    Ok(Some(PathBuf::from(value)))
}

/// All worktrees share one metadata file, so it names the main worktree, also when a command runs in
/// a linked one.
pub(crate) fn main_worktree_root(repository: &GitRepository, repo_root: &Path) -> PathBuf {
    let info = repository.info();
    match info.common_git_dir.parent() {
        Some(root) if info.git_dir != info.common_git_dir => root.to_path_buf(),
        _ => repo_root.to_path_buf(),
    }
}

fn paths_for_repository(repository: &GitRepository) -> Result<WorkspacePaths, WorkspaceInitError> {
    let common_git_dir = &repository.info().common_git_dir;
    WorkspacePaths::from_common_git_dir(common_git_dir).ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "InvalidCommonGitDir".to_owned(),
            message: "repository common git directory has no parent".to_owned(),
        }))
    })
}

pub(crate) fn worktree_name(repository: &GitRepository) -> Result<String, WorkspaceInitError> {
    let info = repository.info();
    if info.git_dir == info.common_git_dir {
        return Ok("main".to_owned());
    }
    info.git_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            WorkspaceInitError::Filesystem(FilesystemError {
                operation: "derive the linked worktree name from".to_owned(),
                path: info.git_dir.clone(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "worktree name is not valid UTF-8",
                ),
            })
        })
}

pub(crate) struct DiagnosticRepositoryContext {
    pub paths: WorkspacePaths,
    pub worktree: String,
    pub head: Option<String>,
    pub reference: Option<String>,
}

pub(crate) fn resolve_diagnostic_repository_context(
    repo_root: &Path,
) -> Result<Option<DiagnosticRepositoryContext>, WorkspaceInitError> {
    let repository = match GitRepository::discover(repo_root) {
        Ok(repository) => repository,
        Err(error)
            if matches!(
                &error,
                GitRepositoryError::Discover(details) if details.code == "NotFound"
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(WorkspaceInitError::Discovery(error)),
    };
    resolve_diagnostic_repository_context_with_repository(&repository).map(Some)
}

pub(crate) fn resolve_diagnostic_repository_context_with_repository(
    repository: &GitRepository,
) -> Result<DiagnosticRepositoryContext, WorkspaceInitError> {
    let info = repository.info();
    let head = info.head.clone();
    let reference = info.head_name.clone();
    let paths = paths_for_repository(repository)?;
    let worktree = worktree_name(repository)?;
    Ok(DiagnosticRepositoryContext {
        paths,
        worktree,
        head,
        reference,
    })
}

fn create_layout(paths: &WorkspacePaths, worktree_name: &str) -> Result<(), WorkspaceInitError> {
    create_directory(paths.root())?;
    create_directory(&paths.worktree_dir(worktree_name))?;
    create_directory(&paths.shelves_root())?;
    create_directory(&paths.locks_dir())?;
    Ok(())
}

fn create_directory(path: &Path) -> Result<(), WorkspaceInitError> {
    fs::create_dir_all(path).map_err(|source| {
        WorkspaceInitError::Filesystem(FilesystemError {
            operation: "create directory".to_owned(),
            path: path.to_path_buf(),
            source,
        })
    })
}

fn read_identity_at(paths: &WorkspacePaths) -> Result<Option<RepoIdentity>, WorkspaceInitError> {
    match fs::metadata(paths.root()) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "inspect workspace".to_owned(),
                path: paths.root().to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "workspace path is not a directory",
                ),
            }));
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "inspect workspace".to_owned(),
                path: paths.root().to_path_buf(),
                source,
            }));
        }
    }

    let path = paths.repo_id_path();
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(stale_workspace(paths));
        }
        Err(source) => {
            return Err(WorkspaceInitError::Identity(IdentityError::Read {
                path,
                source,
            }));
        }
    };
    let identity = raw.trim();
    if identity.is_empty() {
        return Err(stale_workspace(paths));
    }
    Ok(Some(RepoIdentity(identity.to_owned())))
}

fn ensure_identity_at(paths: &WorkspacePaths) -> Result<RepoIdentity, WorkspaceInitError> {
    let workspace_existed = match fs::metadata(paths.root()) {
        Ok(metadata) if metadata.is_dir() => true,
        Ok(_) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "inspect workspace".to_owned(),
                path: paths.root().to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "workspace path is not a directory",
                ),
            }));
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            create_directory(paths.root())?;
            false
        }
        Err(source) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "inspect workspace".to_owned(),
                path: paths.root().to_path_buf(),
                source,
            }));
        }
    };

    let path = paths.repo_id_path();
    match fs::read_to_string(&path) {
        Ok(raw) => {
            let identity = raw.trim();
            if identity.is_empty() {
                return Err(stale_workspace(paths));
            }
            return Ok(RepoIdentity(identity.to_owned()));
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound && workspace_existed => {
            return Err(stale_workspace(paths));
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(WorkspaceInitError::Identity(IdentityError::Read {
                path,
                source,
            }));
        }
    }

    create_identity_at(paths, &Uuid::new_v4().to_string())
}

fn create_identity_at(
    paths: &WorkspacePaths,
    identity: &str,
) -> Result<RepoIdentity, WorkspaceInitError> {
    let path = paths.repo_id_path();
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            return match fs::read_to_string(&path) {
                Ok(raw) if !raw.trim().is_empty() => Ok(RepoIdentity(raw.trim().to_owned())),
                Ok(_) => Err(WorkspaceInitError::Identity(IdentityError::RaceLost {
                    path,
                })),
                Err(source) => Err(WorkspaceInitError::Identity(IdentityError::Read {
                    path,
                    source,
                })),
            };
        }
        Err(source) => {
            return Err(WorkspaceInitError::Identity(IdentityError::Write {
                path,
                source,
            }));
        }
    };
    file.write_all(format!("{identity}\n").as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|source| {
            WorkspaceInitError::Identity(IdentityError::Write {
                path: paths.repo_id_path(),
                source,
            })
        })?;
    Ok(RepoIdentity(identity.to_owned()))
}

fn stale_workspace(paths: &WorkspacePaths) -> WorkspaceInitError {
    WorkspaceInitError::StaleWorkspace(StaleWorkspaceError {
        workspace_dir: paths.root().to_path_buf(),
        missing: REPO_ID_FILE,
    })
}

/// The workspace format of a repository that this binary cannot use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FormatMismatch {
    pub(crate) found: u8,
}

impl FormatMismatch {
    pub(crate) fn is_old(self) -> bool {
        self.found < META_VERSION
    }

    pub(crate) fn error(self) -> String {
        let (age, found) = (
            if self.is_old() { "an older" } else { "a newer" },
            self.found,
        );
        format!(
            "this repository uses {age} undo format (version {found}). This sd needs version {META_VERSION}. Nothing was changed."
        )
    }

    pub(crate) fn hint(self) -> &'static str {
        if self.is_old() {
            "Run `sd doctor fix` to upgrade. It keeps your undo history. Older sd versions cannot use this repository after the upgrade."
        } else {
            "This repository needs a newer sd. Update sd, then try again."
        }
    }

    pub(crate) fn reason(self) -> &'static str {
        if self.is_old() {
            "repo-upgrade-required"
        } else {
            "sd-update-required"
        }
    }
}

fn has_version_1_undo(paths: &WorkspacePaths) -> bool {
    fs::read_dir(paths.journal_undo_snapshots_root()).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.path().join("manifest.json").is_file())
    })
}

/// Reports a workspace format that this binary cannot use. Other metadata problems keep their
/// own errors, so they return `None` here.
pub(crate) fn format_mismatch(repo_root: &Path) -> Option<FormatMismatch> {
    #[derive(serde::Deserialize)]
    struct Version {
        version: u8,
    }
    let root = repo_root
        .ancestors()
        .find(|path| path.join(".git").exists())?;
    // A linked worktree has a .git file, and its workspace is in the main worktree.
    let paths = if root.join(".git").is_dir() {
        WorkspacePaths::from_repo_root(root)
    } else {
        paths_for_repository(&GitRepository::discover(root).ok()?).ok()?
    };
    let found = match fs::read(paths.meta_path()) {
        Ok(bytes) => serde_json::from_slice::<Version>(&bytes).ok()?.version,
        Err(_) if has_version_1_undo(&paths) => 1,
        Err(_) => return None,
    };
    (found != META_VERSION).then_some(FormatMismatch { found })
}

/// Marks the workspace as converted. Call it only after all undo data was converted and checked.
pub(crate) fn publish_format_version(paths: &WorkspacePaths) -> Result<(), WorkspaceInitError> {
    let path = paths.meta_path();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        // The next command creates the file with the current version.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(WorkspaceInitError::Metadata(MetadataError::Read {
                path,
                source,
            }))
        }
    };
    let mut metadata: RepoMeta = serde_json::from_slice(&bytes)
        .map_err(|source| WorkspaceInitError::Metadata(MetadataError::Parse { path, source }))?;
    metadata.version = META_VERSION;
    write_meta_at(paths, &metadata)
}

fn read_meta_at(paths: &WorkspacePaths) -> Result<Option<RepoMeta>, WorkspaceInitError> {
    let path = paths.meta_path();
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(WorkspaceInitError::Metadata(MetadataError::Read {
                path,
                source,
            }));
        }
    };
    let metadata: RepoMeta = serde_json::from_str(&contents).map_err(|source| {
        WorkspaceInitError::Metadata(MetadataError::Parse {
            path: path.clone(),
            source,
        })
    })?;
    if metadata.version != META_VERSION {
        return Err(WorkspaceInitError::Metadata(
            MetadataError::UnsupportedVersion {
                path,
                found: metadata.version,
            },
        ));
    }
    for (field, value) in [
        ("repoId", metadata.repo_id.as_str()),
        ("repoPath", metadata.repo_path.as_str()),
        ("createdAt", metadata.created_at.as_str()),
        ("lastUsed", metadata.last_used.as_str()),
        ("clonePrefix", metadata.clone_prefix.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(WorkspaceInitError::Metadata(MetadataError::Incomplete {
                path: path.clone(),
                field,
            }));
        }
    }
    if metadata.repo_id != metadata.repo_id.trim() {
        return Err(WorkspaceInitError::Metadata(MetadataError::Incomplete {
            path,
            field: "repoId",
        }));
    }
    Ok(Some(metadata))
}

fn replace_metadata_document(temporary_path: &Path, path: &Path) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.get()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "test metadata rename failure",
        ));
    }
    fs::rename(temporary_path, path)
}

fn write_meta_at(paths: &WorkspacePaths, metadata: &RepoMeta) -> Result<(), WorkspaceInitError> {
    let _sample = crate::perf::sample("state:write");
    let path = paths.meta_path();
    let mut contents = serde_json::to_vec_pretty(metadata).map_err(|source| {
        WorkspaceInitError::Metadata(MetadataError::Serialize {
            path: path.clone(),
            source,
        })
    })?;
    contents.push(b'\n');

    let temporary_path = path.with_extension(format!("json.tmp-{}", Uuid::new_v4()));
    let write_result = (|| -> Result<(), io::Error> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)?;
        file.write_all(&contents)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(source) = write_result {
        return Err(WorkspaceInitError::Filesystem(FilesystemError {
            operation: "write metadata temporary file".to_owned(),
            path: temporary_path,
            source,
        }));
    }

    replace_metadata_document(&temporary_path, &path).map_err(|source| {
        let _ = fs::remove_file(&temporary_path);
        WorkspaceInitError::Metadata(MetadataError::Rename {
            path,
            temporary_path,
            source,
        })
    })
}

fn clone_prefix(first_commit: Option<git2::Oid>, repo_root: &Path) -> String {
    if let Some(first_commit) = first_commit {
        return first_commit.to_string().chars().take(4).collect();
    }
    let mut hasher = Sha1::new();
    hasher.update(repo_root.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    digest
        .iter()
        .take(2)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests;
