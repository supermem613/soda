use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::chunks::{drop_assignments, ChunkView};
use crate::git_engine::{rel_repo_path, GitFileMode, GitRepository};
use crate::locks::{self, GuardedError, LockError, LockReleaseError};
use crate::shelf::{ShelfArchive, ShelfFileRecord};
use crate::sidecar::{self, OpenedFile, PendingState, SidecarError, WorkspaceState, STATE_VERSION};
use crate::workspace::{default_pending_state, normalize_workspace_path, DEFAULT_CHANGELIST};
use crate::workspace_ops::{self, ChunkAssignmentRequest, WorkspaceOpError};
use crate::workspace_paths::WorkspacePaths;
use crate::workspace_repair::{MissingWorkspaceOpenedRepairResult, WorkspaceRepairError};

#[derive(Debug)]
pub enum WorkspaceStoreError {
    LockAcquire(LockError),
    LockRelease(LockReleaseError),
    LockCompromised(LockError),
    Sidecar(SidecarError),
    Workspace(WorkspaceOpError),
    WorkspaceRepair(WorkspaceRepairError),
    Reconcile(String),
    CarryJournal,
    CarriedConflict(String),
    Filesystem { path: PathBuf, source: io::Error },
    Git(String),
}

impl fmt::Display for WorkspaceStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LockAcquire(error) => error.fmt(formatter),
            Self::LockRelease(error) => error.fmt(formatter),
            Self::LockCompromised(error) => error.fmt(formatter),
            Self::Sidecar(error) => error.fmt(formatter),
            Self::Workspace(error) => error.fmt(formatter),
            Self::WorkspaceRepair(error) => error.fmt(formatter),
            Self::Reconcile(error) => formatter.write_str(error),
            Self::CarryJournal => formatter
                .write_str("a previous pull was interrupted with carried work not yet recorded."),
            Self::CarriedConflict(paths) => {
                write!(
                    formatter,
                    "cannot submit; unresolved carried conflict in {paths}."
                )
            }
            Self::Filesystem { path, source } => {
                write!(
                    formatter,
                    "could not mutate workspace file {}: {source}",
                    path.display()
                )
            }
            Self::Git(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for WorkspaceStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::LockAcquire(error) | Self::LockCompromised(error) => Some(error),
            Self::LockRelease(error) => Some(error),
            Self::Sidecar(error) => Some(error),
            Self::Workspace(error) => Some(error),
            Self::WorkspaceRepair(error) => Some(error),
            Self::Reconcile(_) | Self::CarryJournal | Self::CarriedConflict(_) => None,
            Self::Filesystem { source, .. } => Some(source),
            Self::Git(_) => None,
        }
    }
}

impl From<SidecarError> for WorkspaceStoreError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

impl From<WorkspaceOpError> for WorkspaceStoreError {
    fn from(error: WorkspaceOpError) -> Self {
        Self::Workspace(error)
    }
}

#[derive(Debug)]
enum MutationError {
    Sidecar(SidecarError),
    Workspace(WorkspaceOpError),
    WorkspaceRepair(WorkspaceRepairError),
    Reconcile(String),
    CarryJournal,
    CarriedConflict(String),
    Filesystem { path: PathBuf, source: io::Error },
    Git(String),
}

impl From<SidecarError> for MutationError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

impl From<WorkspaceOpError> for MutationError {
    fn from(error: WorkspaceOpError) -> Self {
        Self::Workspace(error)
    }
}

impl From<WorkspaceRepairError> for MutationError {
    fn from(error: WorkspaceRepairError) -> Self {
        Self::WorkspaceRepair(error)
    }
}

impl fmt::Display for MutationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sidecar(error) => error.fmt(formatter),
            Self::Workspace(error) => error.fmt(formatter),
            Self::WorkspaceRepair(error) => error.fmt(formatter),
            Self::Reconcile(error) => formatter.write_str(error),
            Self::CarryJournal => formatter
                .write_str("a previous pull was interrupted with carried work not yet recorded."),
            Self::CarriedConflict(paths) => {
                write!(
                    formatter,
                    "cannot submit; unresolved carried conflict in {paths}."
                )
            }
            Self::Filesystem { path, source } => {
                write!(
                    formatter,
                    "could not mutate workspace file {}: {source}",
                    path.display()
                )
            }
            Self::Git(error) => formatter.write_str(error),
        }
    }
}

fn map_mutation_error(error: MutationError) -> WorkspaceStoreError {
    match error {
        MutationError::Sidecar(error) => WorkspaceStoreError::Sidecar(error),
        MutationError::Workspace(error) => WorkspaceStoreError::Workspace(error),
        MutationError::WorkspaceRepair(error) => WorkspaceStoreError::WorkspaceRepair(error),
        MutationError::Reconcile(error) => WorkspaceStoreError::Reconcile(error),
        MutationError::CarryJournal => WorkspaceStoreError::CarryJournal,
        MutationError::CarriedConflict(paths) => WorkspaceStoreError::CarriedConflict(paths),
        MutationError::Filesystem { path, source } => {
            WorkspaceStoreError::Filesystem { path, source }
        }
        MutationError::Git(error) => WorkspaceStoreError::Git(error),
    }
}

fn map_workspace_operation_error(error: WorkspaceStoreError) -> MutationError {
    match error {
        WorkspaceStoreError::Sidecar(error) => MutationError::Sidecar(error),
        WorkspaceStoreError::Workspace(error) => MutationError::Workspace(error),
        WorkspaceStoreError::WorkspaceRepair(error) => MutationError::WorkspaceRepair(error),
        WorkspaceStoreError::Reconcile(error) => MutationError::Reconcile(error),
        WorkspaceStoreError::CarryJournal => MutationError::CarryJournal,
        WorkspaceStoreError::CarriedConflict(paths) => MutationError::CarriedConflict(paths),
        WorkspaceStoreError::Filesystem { path, source } => {
            MutationError::Filesystem { path, source }
        }
        WorkspaceStoreError::Git(error) => MutationError::Git(error),
        other => MutationError::Reconcile(other.to_string()),
    }
}

fn map_guarded<T>(
    result: Result<T, GuardedError<MutationError>>,
) -> Result<T, WorkspaceStoreError> {
    match result {
        Ok(value) => Ok(value),
        Err(GuardedError::Acquire(error)) => Err(WorkspaceStoreError::LockAcquire(error)),
        Err(GuardedError::Release(error)) => Err(WorkspaceStoreError::LockRelease(error)),
        Err(GuardedError::Compromised(error)) => Err(WorkspaceStoreError::LockCompromised(error)),
        Err(GuardedError::Operation(MutationError::Sidecar(error))) => {
            Err(WorkspaceStoreError::Sidecar(error))
        }
        Err(GuardedError::Operation(MutationError::Workspace(error))) => {
            Err(WorkspaceStoreError::Workspace(error))
        }
        Err(GuardedError::Operation(MutationError::WorkspaceRepair(error))) => {
            Err(WorkspaceStoreError::WorkspaceRepair(error))
        }
        Err(GuardedError::Operation(MutationError::Reconcile(error))) => {
            Err(WorkspaceStoreError::Reconcile(error))
        }
        Err(GuardedError::Operation(MutationError::CarryJournal)) => {
            Err(WorkspaceStoreError::CarryJournal)
        }
        Err(GuardedError::Operation(MutationError::CarriedConflict(paths))) => {
            Err(WorkspaceStoreError::CarriedConflict(paths))
        }
        Err(GuardedError::Operation(MutationError::Filesystem { path, source })) => {
            Err(WorkspaceStoreError::Filesystem { path, source })
        }
        Err(GuardedError::Operation(MutationError::Git(error))) => {
            Err(WorkspaceStoreError::Git(error))
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceStore {
    paths: WorkspacePaths,
    worktree: PathBuf,
    repository_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SubmittedRevertResult {
    pub changelist: String,
    pub target: String,
    pub paths: Vec<String>,
}

#[derive(Debug)]
struct SubmittedInverse {
    path: String,
    absolute_path: PathBuf,
    action: String,
    current_blob: Option<git2::Oid>,
    replacement: Option<Vec<u8>>,
    before: Option<Vec<u8>>,
}

struct SubmittedRevertRequest<'a> {
    repo_root: &'a Path,
    repository: &'a GitRepository,
    clone_prefix: &'a str,
    target: git2::Oid,
    force: bool,
    timestamp: &'a str,
}

struct PendingRevertOptions<'a> {
    all: bool,
    shelved_archive: Option<&'a ShelfArchive>,
}

pub struct SubmitWorkspace<'a> {
    store: &'a WorkspaceStore,
}

impl<'a> SubmitWorkspace<'a> {
    pub fn assert_submit_allowed(
        &self,
        submitted_depot_paths: &[String],
    ) -> Result<(), WorkspaceStoreError> {
        self.store
            .assert_submit_allowed_unlocked(submitted_depot_paths)
            .map_err(map_mutation_error)
    }

    pub fn write_pending_under_lock(
        &self,
        state: &PendingState,
    ) -> Result<(), WorkspaceStoreError> {
        self.store
            .write_pending_state(state)
            .map_err(WorkspaceStoreError::Sidecar)
    }

    pub fn record_submitted_head_under_lock(
        &self,
        head: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.store
            .record_submitted_head_unlocked(head, timestamp)
            .map_err(map_mutation_error)
    }
}

impl WorkspaceStore {
    pub fn new(paths: WorkspacePaths, worktree: impl Into<PathBuf>) -> Self {
        Self {
            paths,
            worktree: worktree.into(),
            repository_root: None,
        }
    }

    pub fn with_repository(mut self, repo_root: impl Into<PathBuf>) -> Self {
        self.repository_root = Some(repo_root.into());
        self
    }

    pub fn pending_path(&self) -> PathBuf {
        self.paths.pending_path(&self.worktree)
    }

    pub fn counter_path(&self) -> PathBuf {
        self.paths.counter_path()
    }

    pub fn workspace_root(&self) -> PathBuf {
        self.paths.root().to_path_buf()
    }

    pub fn journal_dir(&self) -> PathBuf {
        self.paths.journal_dir()
    }

    pub fn undo_history_path(&self) -> PathBuf {
        self.paths.journal_undo_history_path()
    }

    pub fn undo_snapshot_root(&self) -> PathBuf {
        self.paths.journal_undo_snapshots_root()
    }

    pub fn undo_lock_path(&self) -> PathBuf {
        self.paths.journal_undo_dir()
    }

    pub fn lock_path(&self) -> PathBuf {
        self.paths.worktree_dir(&self.worktree)
    }

    pub fn unsubmit_transaction_path(&self) -> PathBuf {
        self.paths.unsubmit_transaction_path(&self.worktree)
    }

    pub fn assert_submit_allowed(
        &self,
        submitted_depot_paths: &[String],
    ) -> Result<(), WorkspaceStoreError> {
        let lock_path = self.lock_path();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::submit(),
            || self.assert_submit_allowed_unlocked(submitted_depot_paths),
        ))
    }

    fn assert_submit_allowed_unlocked(
        &self,
        submitted_depot_paths: &[String],
    ) -> Result<(), MutationError> {
        let carry_journal_path = self.paths.carry_journal_path(&self.worktree);
        if crate::conflicts::read_carry_journal(&carry_journal_path)
            .map_err(MutationError::Sidecar)?
            .is_some()
        {
            return Err(MutationError::CarryJournal);
        }

        let conflicts_path = self.paths.conflicts_path(&self.worktree);
        let carried = crate::conflicts::read_carried_conflicts(&conflicts_path)
            .map_err(MutationError::Sidecar)?;
        let blocked = submitted_depot_paths
            .iter()
            .map(|depot_path| crate::conflicts::depot_to_repo_relative(depot_path))
            .filter(|repo_relative| {
                carried
                    .iter()
                    .any(|conflict| conflict.path == *repo_relative)
            })
            .collect::<Vec<_>>();
        if blocked.is_empty() {
            Ok(())
        } else {
            Err(MutationError::CarriedConflict(blocked.join(", ")))
        }
    }
}

mod pending_ops;
mod revert_ops;
mod submitted_revert;

#[cfg(test)]
pub(crate) use pending_ops::{reset_test_pending_write_count, test_pending_write_count};

fn move_revert_destination_is_distinct(destination: &str, source: &str, ignore_case: bool) -> bool {
    !crate::workspace::same_workspace_path_for_case_mode(destination, source, ignore_case)
}

#[cfg(test)]
mod tests;
