use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};
use uuid::Uuid;

use crate::git_engine::{GitErrorDetails, GitRepository, GitRepositoryError};
use crate::sidecar::{self, SidecarError};
use crate::undo::{
    history_restore_journal_path, recover_history_restore,
    recover_redo_retaining_stashes_with_lock, redo_retention_journal_path,
};
use crate::workspace_paths::WorkspacePaths;
use crate::workspace_store::WorkspaceStore;

const WORKSPACE_DIRECTORY: &str = ".sd";
const REPO_ID_FILE: &str = "repo-id";
const META_VERSION: u8 = 1;
const COUNTER_INITIAL_VALUE: &str = "1\n";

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
pub enum WorkspaceInitError {
    Discovery(GitRepositoryError),
    Filesystem(FilesystemError),
    Metadata(MetadataError),
    Identity(IdentityError),
    StaleWorkspace(StaleWorkspaceError),
    Configuration(WorkspaceConfigError),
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
    let repo_root = repo_root.as_ref();
    let timestamp = timestamp.into();
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let paths = paths_for_repository(&repository)?;
    let identity = ensure_identity_at(&paths)?;

    let first_commit = match repository.first_commit() {
        Ok(commit) => commit,
        Err(GitRepositoryError::Reference(GitErrorDetails { code, .. }))
            if code == "UnbornHead" =>
        {
            None
        }
        Err(error) => return Err(WorkspaceInitError::Discovery(error)),
    };
    let origin_url = repository
        .origin_url()
        .map_err(WorkspaceInitError::Discovery)?;
    let clone_prefix = clone_prefix(first_commit, repo_root);
    let worktree_name = worktree_name(&repository)?;

    create_layout(&paths, &worktree_name)?;
    let metadata = match read_meta_at(&paths)? {
        Some(mut metadata) => {
            if metadata.repo_id != identity.as_str() {
                metadata.repo_id = identity.as_str().to_owned();
            }
            metadata.repo_path = repo_root.to_string_lossy().into_owned();
            metadata.origin_url = origin_url;
            if let Some(first_commit) = first_commit {
                metadata.first_commit_sha = Some(first_commit.to_string());
            }
            metadata.last_used = timestamp;
            metadata
        }
        None => {
            let metadata = RepoMeta {
                version: META_VERSION,
                repo_id: identity.as_str().to_owned(),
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

    if read_meta_at(&paths)?.as_ref() != Some(&metadata) {
        write_meta_at(&paths, &metadata)?;
    }
    initialize_counter(&paths)?;
    Ok(metadata)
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

fn cli_workspace_impl(
    repo_root: impl AsRef<Path>,
    timestamp: impl Into<String>,
) -> Result<WorkspaceContext, WorkspaceInitError> {
    let timestamp = timestamp.into();
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let repo_root = repository.info().worktree.clone().ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "MissingWorktree".to_owned(),
            message: "the current repository has no worktree".to_owned(),
        }))
    })?;
    initialize(&repo_root, timestamp.clone())?;
    let paths = paths_for_repository(&repository)?;
    let worktree = worktree_name(&repository)?;
    let store = WorkspaceStore::new(paths, &worktree);
    let profile_dir = read_optional_profile_dir(store.workspace_root());
    recover_workspace_transactions(&store)?;
    if !store.unsubmit_transaction_path().exists()
        && !WorkspacePaths::new(store.workspace_root())
            .merge_transaction_path(&worktree)
            .exists()
    {
        store
            .reconcile(&repository, &timestamp)
            .map_err(|error| WorkspaceInitError::Reconcile(error.to_string()))?;
    }
    Ok(WorkspaceContext {
        repository,
        repo_root,
        store,
        worktree,
        profile_dir,
    })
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
        crate::unsubmit::validate_restart_transaction(&context.repository, &unsubmit_path)
            .map_err(|error| {
                WorkspaceInitError::Recovery(format!(
                    "unsubmit recovery evidence is invalid: {error}"
                ))
            })?;
        return Err(WorkspaceInitError::Recovery(
            "an unsubmit transaction is in progress; resume it with 'sd unsubmit'".to_owned(),
        ));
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

pub fn ensure_repo_identity(
    repo_root: impl AsRef<Path>,
) -> Result<RepoIdentity, WorkspaceInitError> {
    let repository = GitRepository::discover(repo_root).map_err(WorkspaceInitError::Discovery)?;
    let paths = paths_for_repository(&repository)?;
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
    let paths = paths_for_repository(&repository)?;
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
    let repo_dir = common_git_dir.parent().ok_or_else(|| {
        WorkspaceInitError::Discovery(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "InvalidCommonGitDir".to_owned(),
            message: "repository common git directory has no parent".to_owned(),
        }))
    })?;
    Ok(WorkspacePaths::new(repo_dir.join(WORKSPACE_DIRECTORY)))
}

fn worktree_name(repository: &GitRepository) -> Result<String, WorkspaceInitError> {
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

fn create_layout(paths: &WorkspacePaths, worktree_name: &str) -> Result<(), WorkspaceInitError> {
    create_directory(paths.root())?;
    create_directory(&paths.worktree_dir(worktree_name))?;
    create_directory(&paths.shelves_root())?;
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

fn initialize_counter(paths: &WorkspacePaths) -> Result<(), WorkspaceInitError> {
    let path = paths.counter_path();
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            file.write_all(COUNTER_INITIAL_VALUE.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|source| {
                    WorkspaceInitError::Filesystem(FilesystemError {
                        operation: "initialize changelist counter".to_owned(),
                        path: path.clone(),
                        source,
                    })
                })?;
        }
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "create changelist counter".to_owned(),
                path,
                source,
            }));
        }
    }
    Ok(())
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
        Err(source) if source.kind() == io::ErrorKind::NotFound => create_directory(paths.root())?,
        Err(source) => {
            return Err(WorkspaceInitError::Filesystem(FilesystemError {
                operation: "inspect workspace".to_owned(),
                path: paths.root().to_path_buf(),
                source,
            }));
        }
    }

    let path = paths.repo_id_path();
    match fs::read_to_string(&path) {
        Ok(raw) => {
            let identity = raw.trim();
            if identity.is_empty() {
                return Err(stale_workspace(paths));
            }
            return Ok(RepoIdentity(identity.to_owned()));
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(WorkspaceInitError::Identity(IdentityError::Read {
                path,
                source,
            }));
        }
    }

    let identity = Uuid::new_v4().to_string();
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
    Ok(RepoIdentity(identity))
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
    Ok(Some(metadata))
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

    if path.exists() {
        fs::remove_file(&path).map_err(|source| {
            WorkspaceInitError::Metadata(MetadataError::Rename {
                path: path.clone(),
                temporary_path: temporary_path.clone(),
                source,
            })
        })?;
    }
    fs::rename(&temporary_path, &path).map_err(|source| {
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
        initialize, read_profile_dir, read_repo_identity, read_repo_meta, try_repo_identity,
        RepoMeta, WorkspaceConfigError, WorkspaceInitError,
    };
    use crate::test_support::{Required, RequiredErr};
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
    fn first_initialization_creates_identity_metadata_layout_and_counter() {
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
        assert_eq!(repo_id.trim(), metadata.repo_id);
        let serialized = fs::read_to_string(workspace.join("meta.json")).required("read metadata");
        let parsed: RepoMeta = serde_json::from_str(&serialized).required("parse metadata JSON");
        assert_eq!(parsed, metadata);
        assert!(workspace.join("worktrees").join("main").is_dir());
        assert!(workspace.join("shelves").is_dir());
        assert_eq!(
            fs::read_to_string(workspace.join("cl-counter")).required("read counter"),
            "1\n"
        );
    }

    #[test]
    fn re_adoption_preserves_identity_and_counter() {
        let repository = TestRepository::new("readopt");
        let first = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("initialize workspace");
        let identity = fs::read_to_string(repository.workspace().join("repo-id"))
            .required("read initial identity");

        let second = initialize(repository.path(), "2026-01-03T03:04:05.000Z")
            .required("re-adopt workspace");

        assert_eq!(second.repo_id, identity.trim());
        assert_eq!(second.created_at, first.created_at);
        assert_eq!(second.last_used, "2026-01-03T03:04:05.000Z");
        assert_eq!(
            fs::read_to_string(repository.workspace().join("cl-counter"))
                .required("read preserved counter"),
            "1\n"
        );
        assert_eq!(
            read_repo_identity(repository.path())
                .required("read identity")
                .required("identity exists")
                .as_str(),
            identity.trim()
        );
    }

    #[test]
    fn pristine_workspace_is_distinct_from_stale_workspace_and_explicit_init_recovers() {
        let repository = TestRepository::new("stale");
        assert_eq!(
            try_repo_identity(repository.path()).required("read pristine identity"),
            None
        );

        fs::create_dir_all(repository.workspace()).required("create stale workspace");
        let error = try_repo_identity(repository.path()).required_err("stale workspace must fail");
        assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));

        let metadata = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
            .required("recover stale workspace");
        assert!(!metadata.repo_id.is_empty());
        assert!(repository.workspace().join("repo-id").is_file());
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
}
