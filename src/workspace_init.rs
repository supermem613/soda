use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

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
use crate::undo::{
    history_restore_journal_path, recover_history_restore,
    recover_redo_retaining_stashes_with_lock, redo_retention_journal_path,
};
use crate::workspace_paths::WorkspacePaths;
use crate::workspace_store::WorkspaceStore;

const REPO_ID_FILE: &str = "repo-id";
const META_VERSION: u8 = 1;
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
            Self::UnsupportedVersion { path, found } => {
                write!(
                    formatter,
                    "unsupported metadata version {found} at {}",
                    path.display()
                )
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
    let metadata = match existing_metadata {
        Some(existing) => {
            let mut updated = existing.clone();
            updated.repo_path = repo_root.to_string_lossy().into_owned();
            updated.origin_url = origin_url;
            if let Some(first_commit) = first_commit {
                updated.first_commit_sha = Some(first_commit.to_string());
            }
            updated.last_used = timestamp;
            if updated != existing {
                write_meta_at(&paths, &updated)?;
            }
            updated
        }
        None => {
            let metadata = RepoMeta {
                version: META_VERSION,
                repo_id: clone_prefix.clone(),
                repo_path: repo_root.to_string_lossy().into_owned(),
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

fn ensure_workspace_excluded(repository: &GitRepository) -> Result<(), WorkspaceInitError> {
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
    if history_restore_journal_path(store.undo_history_path()).exists()
        || redo_retention_journal_path(store.undo_history_path()).exists()
    {
        return Err(WorkspaceInitError::Recovery(
            "workspace recovery is in progress; complete it before packing".to_owned(),
        ));
    }
    let context = WorkspaceContext {
        repository,
        repo_root,
        store,
        worktree,
        profile_dir,
    };
    reject_incomplete_transactions(&context)?;
    Ok(context)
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

pub fn transaction_barrier(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<(), WorkspaceInitError> {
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
    let timestamp = timestamp.into();
    let repo_root = repository.info().worktree.clone().ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "MissingWorktree".to_owned(),
            message: "the current repository has no worktree".to_owned(),
        }))
    })?;
    initialize_with_repository(&repository, &repo_root, timestamp.clone(), false)?;
    let paths = paths_for_repository(&repository)?;
    let identity = read_identity_at(&paths)?.ok_or_else(|| stale_workspace(&paths))?;
    let worktree = worktree_name(&repository)?;
    let store = WorkspaceStore::new(paths, &worktree).with_repository(&repo_root);
    let profile_dir = read_optional_profile_dir(store.workspace_root());
    if let Ok(Some(profile_dir)) = profile_dir.as_ref() {
        repair_profile_sidequest_identities(profile_dir, &identity)?;
    }
    recover_workspace_transactions(&store)?;
    let unsubmit_state =
        crate::unsubmit::inspect_unsubmit_transaction(&store.unsubmit_transaction_path())
            .map_err(|error| WorkspaceInitError::Reconcile(error.to_string()))?;
    if matches!(
        unsubmit_state,
        crate::unsubmit::UnsubmitTransactionState::Missing
            | crate::unsubmit::UnsubmitTransactionState::Complete
    ) && !WorkspacePaths::new(store.workspace_root())
        .merge_transaction_path(&worktree)
        .exists()
    {
        store
            .reconcile(&repository, &timestamp)
            .map_err(|error| WorkspaceInitError::Reconcile(error.to_string()))?;
    }
    crate::interlock::ensure_git_interlock_with_repository(&repository, &repo_root).map_err(
        |error| WorkspaceInitError::Reconcile(format!("could not repair git interlock: {error}")),
    )?;
    Ok(WorkspaceContext {
        repository,
        repo_root,
        store,
        worktree,
        profile_dir,
    })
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
        crate::merge::validate_restart_transaction(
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
        match crate::unsubmit::validate_restart_transaction(&context.repository, &unsubmit_path)
            .map_err(|error| {
                WorkspaceInitError::Recovery(format!(
                    "unsubmit recovery evidence is invalid: {error}"
                ))
            })? {
            crate::unsubmit::UnsubmitTransactionState::Active => {
                return Err(WorkspaceInitError::Recovery(
                    "an unsubmit transaction is in progress; resume it with 'sd unsubmit'"
                        .to_owned(),
                ));
            }
            crate::unsubmit::UnsubmitTransactionState::Complete
            | crate::unsubmit::UnsubmitTransactionState::Missing => {}
        }
    }
    Ok(())
}

fn recover_workspace_transactions(store: &WorkspaceStore) -> Result<(), WorkspaceInitError> {
    let history_path = store.undo_history_path();
    if history_restore_journal_path(&history_path).exists() {
        recover_history_restore(&history_path, store.undo_lock_path()).map_err(|error| {
            WorkspaceInitError::Undo(format!("undo history recovery failed: {error}"))
        })?;
    }
    if redo_retention_journal_path(&history_path).exists() {
        recover_redo_retaining_stashes_with_lock(
            &history_path,
            store.undo_lock_path(),
            store.undo_snapshot_root(),
        )
        .map_err(|error| {
            WorkspaceInitError::Undo(format!("redo retention recovery failed: {error}"))
        })?;
    }
    Ok(())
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
mod tests {
    use super::{
        cli_workspace, initialize, initialize_or_adopt, read_profile_dir, read_repo_identity,
        read_repo_meta, try_repo_identity, write_meta_at, RepoMeta, SidequestRegistryError,
        WorkspaceConfigError, WorkspaceInitError, FAIL_METADATA_RENAME_FOR_TEST,
    };
    use crate::test_support::{Required, RequiredErr};
    use crate::workspace_paths::WorkspacePaths;
    use git2::{Repository, Signature};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestRepository {
        path: PathBuf,
    }

    impl TestRepository {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("test clock is before Unix epoch")
                .as_nanos();
            let path = PathBuf::from("target")
                .join("workspace-init-tests")
                .join(format!("{name}-{unique}"));
            fs::create_dir_all(&path).required("create test repository directory");
            let repository = Repository::init(&path).required("initialize test repository");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .required("create test signature");
            let tree = repository
                .treebuilder(None)
                .required("create test tree builder");
            let tree_id = tree.write().required("write test tree");
            let tree = repository.find_tree(tree_id).required("find test tree");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "workspace init test",
                    &tree,
                    &[],
                )
                .required("create test commit");
            repository
                .remote("origin", "https://example.invalid/soda.git")
                .required("create test origin");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn workspace(&self) -> PathBuf {
            self.path.join(".sd")
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).required("remove test repository");
        }
    }

    #[test]
    fn initialization_prepares_locks_dir_without_legacy_unsubmit_guard() {
        let repository = TestRepository::new("locks-layout");
        initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize workspace layout");
        let paths = super::WorkspacePaths::from_repo_root(repository.path());
        assert!(paths.locks_dir().is_dir());
        assert!(!paths.root().join("unsubmit-guard").exists());
        initialize(repository.path(), "2026-01-03T03:04:05.000Z").required("reuse existing layout");
        assert!(paths.locks_dir().is_dir());
    }

    #[test]
    fn first_initialization_creates_identity_metadata_and_layout() {
        let repository = TestRepository::new("first");
        let timestamp = "2026-01-02T03:04:05.000Z";
        let metadata = initialize(repository.path(), timestamp).required("initialize workspace");

        assert_eq!(metadata.version, 1);
        assert_eq!(metadata.repo_path, repository.path().to_string_lossy());
        assert_eq!(
            metadata.origin_url,
            Some("https://example.invalid/soda.git".to_owned())
        );
        assert!(metadata.first_commit_sha.is_some());
        assert_eq!(metadata.clone_prefix.len(), 4);
        assert_eq!(metadata.created_at, timestamp);
        assert_eq!(metadata.last_used, timestamp);
        assert!(!metadata.repo_id.is_empty());

        let workspace = repository.workspace();
        let repo_id =
            fs::read_to_string(workspace.join("repo-id")).required("read repository identity");
        assert_ne!(repo_id.trim(), metadata.repo_id);
        assert_eq!(metadata.repo_id, metadata.clone_prefix);
        let serialized = fs::read_to_string(workspace.join("meta.json")).required("read metadata");
        let parsed: RepoMeta = serde_json::from_str(&serialized).required("parse metadata JSON");
        assert_eq!(parsed, metadata);
        assert!(workspace.join("worktrees").join("main").is_dir());
        assert!(workspace.join("shelves").is_dir());
        assert!(!workspace.join("cl-counter").exists());
    }

    #[test]
    fn cli_workspace_keeps_stored_first_commit_until_explicit_refresh() {
        let repository = TestRepository::new("stored-first-commit");
        let live_sha = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize workspace")
            .first_commit_sha
            .required("initialization records first commit");
        let metadata_path = repository.workspace().join("meta.json");
        let mut metadata: RepoMeta =
            serde_json::from_str(&fs::read_to_string(&metadata_path).required("read metadata"))
                .required("parse metadata");
        metadata.first_commit_sha = Some("sentinel-not-a-commit".to_owned());
        fs::write(
            &metadata_path,
            serde_json::to_vec(&metadata).required("serialize metadata"),
        )
        .required("replace stored first commit");

        cli_workspace(repository.path(), "2026-02-03T04:05:06.000Z")
            .required("open workspace without refreshing first commit");
        let stored = read_repo_meta(repository.path())
            .required("read metadata after opening")
            .required("metadata exists after opening");
        assert_eq!(
            stored.first_commit_sha.as_deref(),
            Some("sentinel-not-a-commit")
        );
        assert_eq!(stored.last_used, "2026-02-03T04:05:06.000Z");

        let refreshed = initialize_or_adopt(repository.path(), "2026-03-04T05:06:07.000Z")
            .required("explicitly refresh first commit");
        assert_eq!(
            refreshed.first_commit_sha.as_deref(),
            Some(live_sha.as_str())
        );
    }

    #[test]
    fn re_adoption_preserves_identity_without_creating_counter() {
        let repository = TestRepository::new("readopt");
        let first = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize workspace");
        let identity = fs::read_to_string(repository.workspace().join("repo-id"))
            .required("read initial identity");

        let second = initialize(repository.path(), "2026-01-03T03:04:05.000Z")
            .required("re-adopt workspace");

        assert_eq!(second.repo_id, first.repo_id);
        assert_eq!(second.created_at, first.created_at);
        assert_eq!(second.last_used, "2026-01-03T03:04:05.000Z");
        assert!(!repository.workspace().join("cl-counter").exists());
        assert_eq!(
            read_repo_identity(repository.path())
                .required("read identity")
                .required("identity exists")
                .as_str(),
            identity.trim()
        );
    }

    #[test]
    fn pristine_workspace_is_distinct_from_stale_workspace_and_stale_init_fails_closed() {
        let repository = TestRepository::new("stale");
        assert_eq!(
            try_repo_identity(repository.path()).required("read pristine identity"),
            None
        );

        fs::create_dir_all(repository.workspace()).required("create stale workspace");
        let error = try_repo_identity(repository.path()).required_err("stale workspace must fail");
        assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));

        let error = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required_err("stale initialization must fail");
        assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));
    }

    #[test]
    fn missing_identity_requires_explicit_workspace_repair() {
        let repository = TestRepository::new("backfill");
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");
        let workspace = repository.workspace();
        let identity_path = workspace.join("repo-id");
        fs::remove_file(&identity_path).required("remove identity for backfill");
        let metadata_before = fs::read_to_string(workspace.join("meta.json"))
            .required("read metadata before backfill");

        let error = initialize(repository.path(), "2026-01-03T03:04:05.000Z")
            .required_err("stale workspace identity must fail");
        assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));
        assert_eq!(
            fs::read_to_string(workspace.join("meta.json"))
                .required("read metadata after failed initialization"),
            metadata_before
        );
    }

    #[test]
    fn metadata_clone_prefix_is_independent_from_repository_identity() {
        let repository = TestRepository::new("identity-mismatch");
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");
        let workspace = repository.workspace();
        let identity_path = workspace.join("repo-id");
        let identity = fs::read_to_string(&identity_path).required("read identity");
        let metadata_path = workspace.join("meta.json");
        let mut metadata: RepoMeta =
            serde_json::from_str(&fs::read_to_string(&metadata_path).required("read metadata"))
                .required("parse metadata");
        metadata.repo_id = "different-repository".to_owned();
        fs::write(
            &metadata_path,
            serde_json::to_vec(&metadata).required("serialize mismatched metadata"),
        )
        .required("write mismatched metadata");

        let refreshed = initialize(repository.path(), "2026-01-03T03:04:05.000Z")
            .required("metadata clone prefix must remain independent");
        assert_eq!(refreshed.repo_id, "different-repository");
        assert_eq!(
            fs::read_to_string(identity_path).required("read preserved identity"),
            identity
        );
    }

    #[test]
    fn incomplete_metadata_without_identity_is_rejected_as_stale_workspace() {
        let repository = TestRepository::new("incomplete-metadata");
        let workspace = repository.workspace();
        fs::create_dir_all(&workspace).required("create workspace");
        fs::write(
            workspace.join("meta.json"),
            br#"{"version":1,"repoId":"identity"}"#,
        )
        .required("write incomplete metadata");

        let error = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required_err("incomplete metadata must fail");
        assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));
        assert!(!workspace.join("repo-id").exists());
    }

    #[test]
    fn metadata_reader_preserves_the_wire_shape() {
        let repository = TestRepository::new("metadata");
        let initialized = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize metadata");
        let read = read_repo_meta(repository.path())
            .required("read metadata")
            .required("metadata exists");
        assert_eq!(read, initialized);
        assert!(serde_json::to_string(&read)
            .required("serialize metadata")
            .contains("\"firstCommitSha\""));
    }

    #[test]
    fn metadata_publication_failure_preserves_previous_document() {
        let repository = TestRepository::new("metadata-publication");
        let metadata = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize publication metadata");
        let meta_path = repository.workspace().join("meta.json");
        let previous = fs::read(&meta_path).required("read previous metadata");
        let paths = WorkspacePaths::new(repository.workspace());
        let mut replacement = metadata.clone();
        replacement.last_used = "2026-01-02T04:05:06.000Z".to_owned();

        FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.set(true));
        let error = write_meta_at(&paths, &replacement)
            .required_err("metadata rename failure must be returned");
        assert!(matches!(error, WorkspaceInitError::Metadata(_)));
        assert_eq!(
            fs::read(&meta_path).required("read preserved metadata"),
            previous
        );
        assert!(fs::read_dir(repository.workspace())
            .required("read metadata workspace")
            .filter_map(|entry| entry.ok())
            .all(|entry| !entry.file_name().to_string_lossy().contains(".json.tmp-")));
        FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.set(false));

        write_meta_at(&paths, &replacement).required("publish replacement metadata");
        assert_ne!(
            fs::read(&meta_path).required("read replacement metadata"),
            previous
        );
        FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.set(false));
    }

    #[test]
    fn profile_sidequest_identity_backfill_matches_only_the_same_clone() {
        let repository = TestRepository::new("sidequest-identity-match");
        let other_repository = TestRepository::new("sidequest-identity-other");
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize repository");
        initialize(other_repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize other repository");
        let profile = repository.path().join("profile");
        let path = profile.join("sidequests.json");
        fs::create_dir_all(&profile).required("create profile directory");
        let current_root = repository.path().to_string_lossy().to_string();
        let other_root = other_repository.path().to_string_lossy().to_string();
        let registry = serde_json::json!({
            "version": 2,
            "sidequests": {
                "active-same": {
                    "name": "active-same",
                    "repoRoot": current_root,
                    "state": "active"
                },
                "finishing-same": {
                    "name": "finishing-same",
                    "repoRoot": repository.path().to_string_lossy(),
                    "state": "finishing"
                },
                "active-other": {
                    "name": "active-other",
                    "repoRoot": other_root,
                    "state": "active"
                },
                "active-existing": {
                    "name": "active-existing",
                    "repoRoot": repository.path().to_string_lossy(),
                    "repoIdentity": "repo:existing",
                    "state": "active"
                },
                "published-same": {
                    "name": "published-same",
                    "repoRoot": repository.path().to_string_lossy(),
                    "state": "published"
                },
                "finishing-unreadable": {
                    "name": "finishing-unreadable",
                    "repoRoot": repository.path().join("missing").to_string_lossy(),
                    "state": "finishing"
                }
            }
        });
        fs::write(
            &path,
            serde_json::to_vec(&registry).required("serialize sidequest registry"),
        )
        .required("write sidequest registry");

        let identity = read_repo_identity(repository.path())
            .required("read identity")
            .required("identity exists");
        super::repair_profile_sidequest_identities(&profile, &identity)
            .required("backfill sidequest identities");

        let repaired: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).required("read repaired registry"))
                .required("parse repaired registry");
        assert_eq!(
            repaired["sidequests"]["active-same"]["repoIdentity"],
            format!("repo:{}", identity.as_str())
        );
        assert_eq!(
            repaired["sidequests"]["finishing-same"]["repoIdentity"],
            format!("repo:{}", identity.as_str())
        );
        assert!(repaired["sidequests"]["active-other"]["repoIdentity"].is_null());
        assert_eq!(
            repaired["sidequests"]["active-existing"]["repoIdentity"],
            "repo:existing"
        );
        assert!(repaired["sidequests"]["published-same"]["repoIdentity"].is_null());
        assert!(repaired["sidequests"]["finishing-unreadable"]["repoIdentity"].is_null());
    }

    #[test]
    fn profile_sidequest_identity_backfill_rejects_invalid_registry_evidence() {
        let repository = TestRepository::new("sidequest-identity-invalid");
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize repository");
        let profile = repository.path().join("profile");
        let path = profile.join("sidequests.json");
        fs::create_dir_all(&profile).required("create profile directory");
        let current_identity = read_repo_identity(repository.path())
            .required("read identity")
            .required("identity exists");

        for (contents, expected) in [
            (
                br#"{"version":2,"sidequests":["invalid"]}"#.to_vec(),
                "invalid sidequest registry",
            ),
            (
                br#"{"version":3,"sidequests":{}}"#.to_vec(),
                "unsupported sidequest registry version",
            ),
            (br#"{"version":2,"sidequests":}"#.to_vec(), "parse sidecar"),
        ] {
            fs::write(&path, &contents).required("write invalid registry");
            let before = fs::read(&path).required("read invalid registry");
            let error = super::repair_profile_sidequest_identities(&profile, &current_identity)
                .required_err("invalid registry must fail");
            assert!(matches!(
                error,
                WorkspaceInitError::SidequestRegistry(
                    SidequestRegistryError::Invalid { .. }
                        | SidequestRegistryError::UnsupportedVersion { .. }
                        | SidequestRegistryError::Sidecar(_)
                )
            ));
            assert_eq!(
                fs::read(&path).required("read preserved invalid registry"),
                before,
                "{expected}"
            );
        }
    }

    #[test]
    fn profile_sidequest_identity_backfill_is_idempotent_and_runs_at_startup() {
        let repository = TestRepository::new("sidequest-identity-startup");
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize repository");
        let profile = repository.path().join("profile");
        let path = profile.join("sidequests.json");
        let workspace = repository.workspace();
        fs::create_dir_all(&profile).required("create profile directory");
        fs::write(
            workspace.join("config.json"),
            serde_json::to_vec(&serde_json::json!({
                "profileDir": profile.to_string_lossy()
            }))
            .required("serialize workspace config"),
        )
        .required("write workspace config");
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "version": 2,
                "sidequests": {
                    "startup-entry": {
                        "repoRoot": repository.path().to_string_lossy(),
                        "state": "active"
                    }
                }
            }))
            .required("serialize startup registry"),
        )
        .required("write startup registry");

        cli_workspace(repository.path(), "2026-01-03T03:04:05.000Z")
            .required("run startup backfill");
        let after_first_startup = fs::read(&path).required("read first startup result");
        cli_workspace(repository.path(), "2026-01-04T03:04:05.000Z")
            .required("run idempotent startup backfill");
        let after_second_startup = fs::read(&path).required("read second startup result");

        assert_eq!(after_first_startup, after_second_startup);
        let repaired: serde_json::Value =
            serde_json::from_slice(&after_second_startup).required("parse startup registry");
        let identity = read_repo_identity(repository.path())
            .required("read identity")
            .required("identity exists");
        assert_eq!(
            repaired["sidequests"]["startup-entry"]["repoIdentity"],
            format!("repo:{}", identity.as_str())
        );
    }

    #[test]
    fn sidequest_snapshot_requires_explicit_profile_dir() {
        let repository = TestRepository::new("sidequest-snapshot-profile");
        let workspace = repository.workspace();
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");

        let missing = read_profile_dir(&workspace).required_err("missing profileDir must fail");
        assert!(matches!(
            missing,
            WorkspaceConfigError::MissingProfileDir { .. }
        ));

        fs::write(workspace.join("config.json"), br#"{"profileDir":"  "}"#)
            .required("write invalid profileDir");
        let invalid = read_profile_dir(&workspace).required_err("invalid profileDir must fail");
        assert!(matches!(
            invalid,
            WorkspaceConfigError::InvalidProfileDir { .. }
        ));
    }

    #[test]
    fn sidequest_identity_repair_uses_canonical_global_registry_lock() {
        let repository = TestRepository::new("sidequest-repair-lock-scope");
        let profile = repository.path().join(".profile");
        fs::create_dir_all(&profile).required("create profile dir");
        let identity = super::RepoIdentity("0123456789abcdef".to_owned());
        let fast = crate::locks::LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

        let mut held = crate::locks::acquire_resource(
            &crate::locks::LockResource::global_sidequest_registry(&profile),
            fast.clone(),
        )
        .required("hold canonical registry lock");
        let error =
            super::repair_profile_sidequest_identities_with_options(&profile, &identity, fast)
                .required_err("repair must contend on canonical global sidequest registry lock");
        assert!(matches!(
            error,
            WorkspaceInitError::SidequestRegistry(SidequestRegistryError::LockAcquire(
                crate::locks::LockError::Contended { .. }
            ))
        ));
        held.release().required("release canonical registry lock");
    }
}
