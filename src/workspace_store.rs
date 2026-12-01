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
        sidecar::write_pending(&self.store.pending_path(), state)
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

    pub fn with_submit_lock<T, E, F>(
        &self,
        timestamp: &str,
        operation: F,
    ) -> Result<Result<T, E>, WorkspaceStoreError>
    where
        F: FnOnce(&mut PendingState, &SubmitWorkspace<'_>) -> Result<T, E>,
    {
        let pending_path = self.pending_path();
        let carry_journal_path = self.paths.carry_journal_path(&self.worktree);
        let lock_path = self.lock_path();
        let fallback = default_pending_state(timestamp);
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::submit(),
            || {
                if crate::conflicts::read_carry_journal(&carry_journal_path)
                    .map_err(MutationError::Sidecar)?
                    .is_some()
                {
                    return Err(MutationError::CarryJournal);
                }

                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                let submit = SubmitWorkspace { store: self };
                Ok(operation(&mut state, &submit))
            },
        ))
    }

    pub fn read(&self, timestamp: impl Into<String>) -> Result<PendingState, WorkspaceStoreError> {
        let (state, _) =
            sidecar::read_pending(&self.pending_path(), default_pending_state(timestamp))
                .map_err(WorkspaceStoreError::Sidecar)?;
        Ok(state)
    }

    pub fn with_pending_lock<T, F>(
        &self,
        timestamp: &str,
        operation: F,
    ) -> Result<T, WorkspaceStoreError>
    where
        F: FnOnce(&mut PendingState) -> Result<T, WorkspaceStoreError>,
    {
        let pending_path = self.pending_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(timestamp);
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                let result = operation(&mut state).map_err(map_workspace_operation_error)?;
                sidecar::write_pending(&pending_path, &state).map_err(MutationError::Sidecar)?;
                Ok(result)
            },
        ))
    }

    fn mutate<T, F>(&self, timestamp: &str, operation: F) -> Result<T, WorkspaceStoreError>
    where
        F: FnOnce(&mut PendingState) -> Result<T, WorkspaceOpError>,
    {
        let pending_path = self.pending_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(timestamp);
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                let result = operation(&mut state).map_err(MutationError::Workspace)?;
                sidecar::write_pending(&pending_path, &state).map_err(MutationError::Sidecar)?;
                Ok(result)
            },
        ))
    }

    fn mutate_workspace_repair<T, F>(
        &self,
        timestamp: &str,
        operation: F,
    ) -> Result<T, WorkspaceStoreError>
    where
        F: FnOnce(&mut PendingState) -> Result<(T, bool), WorkspaceRepairError>,
    {
        let pending_path = self.pending_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(timestamp);
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                let (result, changed) =
                    operation(&mut state).map_err(MutationError::WorkspaceRepair)?;
                if changed {
                    sidecar::write_pending(&pending_path, &state)
                        .map_err(MutationError::Sidecar)?;
                }
                Ok(result)
            },
        ))
    }

    pub fn reconcile(
        &self,
        repository: &crate::git_engine::GitRepository,
        timestamp: &str,
    ) -> Result<crate::reconcile::ReconcileReport, WorkspaceStoreError> {
        let pending_fallback = default_pending_state(timestamp.to_owned());
        let state_fallback = WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        };

        self.reconcile_with_writers(
            repository,
            timestamp,
            pending_fallback,
            state_fallback,
            sidecar::write_pending,
            sidecar::write_state,
        )
    }

    fn reconcile_with_writers<FP, FS>(
        &self,
        repository: &crate::git_engine::GitRepository,
        timestamp: &str,
        pending_fallback: PendingState,
        state_fallback: WorkspaceState,
        write_pending: FP,
        write_state: FS,
    ) -> Result<crate::reconcile::ReconcileReport, WorkspaceStoreError>
    where
        FP: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
        FS: FnOnce(&Path, &WorkspaceState) -> Result<(), SidecarError>,
    {
        let lock_path = self.lock_path();
        let pending_path = self.pending_path();
        let state_path = self.paths.state_path(&self.worktree);

        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let (pending, _) = sidecar::read_pending(&pending_path, pending_fallback.clone())
                    .map_err(MutationError::Sidecar)?;
                let (state_before, _) =
                    sidecar::read_state_strict(&state_path, state_fallback.clone())
                        .map_err(MutationError::Sidecar)?;

                let mut next_pending = pending.clone();
                let mut next_state = state_before.clone();
                let report = crate::reconcile::reconcile(
                    repository,
                    &mut next_pending,
                    &mut next_state,
                    timestamp,
                )
                .map_err(|error| MutationError::Reconcile(error.to_string()))?;

                if next_pending != pending {
                    write_pending(&pending_path, &next_pending).map_err(MutationError::Sidecar)?;
                }
                if next_state != state_before {
                    write_state(&state_path, &next_state).map_err(MutationError::Sidecar)?;
                }
                Ok(report)
            },
        ))
    }

    pub fn create_changelist(
        &self,
        name: &str,
        description: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::create_changelist(state, name, description, timestamp)
        })
    }

    pub fn delete_changelist(
        &self,
        name: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::delete_changelist(state, name)
        })
    }

    pub fn reword_changelist(
        &self,
        name: &str,
        description: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::reword_changelist(state, name, description, timestamp)
        })
    }

    pub fn revert_opened_files(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        all: bool,
        timestamp: &str,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError> {
        self.revert_opened_files_with_pending_writer(
            repo_root,
            paths,
            changelist,
            all,
            timestamp,
            sidecar::write_pending,
        )
    }

    pub(crate) fn revert_shelved_files(
        &self,
        repo_root: &Path,
        changelist: &str,
        archive: &ShelfArchive,
        timestamp: &str,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError> {
        self.revert_opened_files_with_options(
            repo_root,
            &[],
            Some(changelist),
            PendingRevertOptions {
                all: true,
                shelved_archive: Some(archive),
            },
            timestamp,
            sidecar::write_pending,
        )
    }

    pub(crate) fn revert_opened_files_with_pending_writer<F>(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        all: bool,
        timestamp: &str,
        write_pending: F,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        self.revert_opened_files_with_options(
            repo_root,
            paths,
            changelist,
            PendingRevertOptions {
                all,
                shelved_archive: None,
            },
            timestamp,
            write_pending,
        )
    }

    fn revert_opened_files_with_options<F>(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        options: PendingRevertOptions<'_>,
        timestamp: &str,
        write_pending: F,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        let pending_path = self.pending_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(timestamp);
        let repo_root = repo_root.to_path_buf();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                if state.transition.is_some() {
                    return Err(MutationError::Reconcile(
                        "unsupported pending ownership transition for native revert".to_owned(),
                    ));
                }
                if let Some(ownership) = &state.ownership {
                    for (path, checkpoint) in ownership {
                        match checkpoint {
                            sidecar::OwnershipCheckpoint::UnresolvedFile(_) => {
                                return Err(MutationError::Reconcile(format!(
                                    "unsupported unresolved-file checkpoint for {path}"
                                )));
                            }
                            sidecar::OwnershipCheckpoint::Text(text)
                                if text.regions.iter().any(|region| {
                                    matches!(region, sidecar::OwnershipRegion::Unresolved { .. })
                                }) =>
                            {
                                return Err(MutationError::Reconcile(format!(
                                    "unsupported unresolved text region for {path}"
                                )));
                            }
                            sidecar::OwnershipCheckpoint::Text(_) => {}
                        }
                    }
                }
                let targets =
                    workspace_ops::select_revert_targets(&state, paths, changelist, options.all)
                        .map_err(MutationError::Workspace)?;
                let mut archived_records =
                    std::collections::BTreeMap::<String, &ShelfFileRecord>::new();
                if let Some(archive) = options.shelved_archive {
                    for record in &archive.files {
                        if archived_records
                            .insert(normalize_workspace_path(&record.depot_path), record)
                            .is_some()
                        {
                            return Err(MutationError::Reconcile(format!(
                                "shelf archive contains duplicate depot path '{}'.",
                                record.depot_path
                            )));
                        }
                    }
                    if archived_records.len() != targets.len() {
                        return Err(MutationError::Reconcile(format!(
                            "selected files changed since shelf publication: archive contains {} \
                             paths but {} files were selected.",
                            archived_records.len(),
                            targets.len()
                        )));
                    }
                }
                let repository = if targets
                    .iter()
                    .any(|target| matches!(target.file.action.as_str(), "edit" | "delete" | "move"))
                {
                    Some(
                        GitRepository::discover(&repo_root)
                            .map_err(|error| MutationError::Git(error.to_string()))?,
                    )
                } else {
                    None
                };
                let mut original_files = std::collections::BTreeMap::new();
                for target in &targets {
                    let archived_record = if options.shelved_archive.is_some() {
                        let record = archived_records
                            .get(&normalize_workspace_path(&target.file.depot_path))
                            .copied()
                            .ok_or_else(|| {
                                MutationError::Reconcile(format!(
                                    "opened file {} changed since shelf publication: no matching \
                                     archived path.",
                                    target.file.depot_path
                                ))
                            })?;
                        if record.action.as_str() != target.file.action {
                            return Err(MutationError::Reconcile(format!(
                                "opened file {} changed since shelf publication: selected action \
                                 '{}' does not match archived action '{}'.",
                                target.file.depot_path,
                                target.file.action,
                                record.action.as_str()
                            )));
                        }
                        Some(record)
                    } else {
                        None
                    };
                    let path = repo_root.join(&target.file.workspace_path);
                    let recorded_path = Path::new(&target.file.workspace_path);
                    let repository_path = if recorded_path.is_absolute() {
                        rel_repo_path(recorded_path, &repo_root)
                    } else {
                        target.file.workspace_path.replace('\\', "/")
                    };
                    if target.file.action == "delete" {
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked delete without a repository.".to_owned(),
                            )
                        })?;
                        let recorded_mode = repository
                            .read_head_file_mode(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {} file mode: {error}",
                                    target.file.workspace_path
                                ))
                            })?;
                        if recorded_mode != GitFileMode::Regular {
                            return Err(MutationError::Git(format!(
                                "could not restore {}: recorded Git file mode \
                                 {recorded_mode:?} is unsupported; revert supports only \
                                 regular files.",
                                target.file.workspace_path
                            )));
                        }
                        let worktree_mode = repository
                            .read_worktree_file_mode(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not inspect {} before revert: {error}",
                                    target.file.workspace_path
                                ))
                            })?;
                        if matches!(
                            worktree_mode,
                            GitFileMode::Executable | GitFileMode::Symlink | GitFileMode::Directory
                        ) {
                            return Err(MutationError::Git(format!(
                                "could not restore {}: current workspace file type \
                                 {worktree_mode:?} is unsupported.",
                                target.file.workspace_path
                            )));
                        }
                    }
                    let before = match fs::read(&path) {
                        Ok(bytes) => Some(bytes),
                        Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                        Err(source) => {
                            return Err(MutationError::Filesystem {
                                path: path.clone(),
                                source,
                            });
                        }
                    };
                    if let Some(record) = archived_record {
                        let matches_published = if target.file.action == "edit"
                            && target.file.file_type == "text"
                        {
                            let assignments = state
                                .chunk_ownership
                                .as_ref()
                                .and_then(|ownership| ownership.get(&target.file.depot_path))
                                .cloned()
                                .unwrap_or_default();
                            if assignments.is_empty() {
                                record.changed.as_deref() == before.as_deref()
                            } else {
                                let repository = repository.as_ref().ok_or_else(|| {
                                    MutationError::Git(
                                        "could not verify chunked shelf edit without a repository."
                                            .to_owned(),
                                    )
                                })?;
                                let head = repository
                                    .read_head_worktree_form(&repository_path)
                                    .map_err(|error| {
                                        MutationError::Git(format!(
                                            "could not verify HEAD for chunked shelf edit of {}: {error}",
                                            target.file.workspace_path
                                        ))
                                    })?
                                    .ok_or_else(|| {
                                        MutationError::Git(format!(
                                            "could not verify {}: HEAD has no file content.",
                                            target.file.workspace_path
                                        ))
                                    })?;
                                let selected = crate::chunks::materialize_with_ownership(
                                    &head,
                                    before.as_deref().unwrap_or_default(),
                                    &assignments,
                                    &target.changelist,
                                    DEFAULT_CHANGELIST,
                                );
                                record.changed.as_deref() == Some(selected.as_slice())
                            }
                        } else {
                            record.changed.as_deref() == before.as_deref()
                        };
                        if !matches_published {
                            return Err(MutationError::Reconcile(format!(
                                "opened file {} changed since shelf publication: current bytes \
                                 do not match the published archive.",
                                target.file.depot_path
                            )));
                        }
                    }
                    if target.file.action == "add" && before.is_none() {
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        });
                    }
                    if target.file.action == "edit" && before.is_none() {
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        });
                    }
                    original_files.entry(path).or_insert(before);
                    if target.file.action == "move" {
                        if let Some(moved_from) = target.file.moved_from.as_deref() {
                            let old_path = repo_root.join(moved_from);
                            if let std::collections::btree_map::Entry::Vacant(entry) =
                                original_files.entry(old_path)
                            {
                                let old_before = match fs::read(entry.key()) {
                                    Ok(bytes) => Some(bytes),
                                    Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                                    Err(source) => {
                                        return Err(MutationError::Filesystem {
                                            path: entry.key().clone(),
                                            source,
                                        });
                                    }
                                };
                                entry.insert(old_before);
                            }
                        }
                    }
                }

                let mut planned_state = state.clone();
                let mut planned_files = std::collections::BTreeMap::new();
                let mut extra_planned_files =
                    std::collections::BTreeMap::<PathBuf, Option<Vec<u8>>>::new();
                for target in &targets {
                    let path = repo_root.join(&target.file.workspace_path);
                    let recorded_path = Path::new(&target.file.workspace_path);
                    let repository_path = if recorded_path.is_absolute() {
                        rel_repo_path(recorded_path, &repo_root)
                    } else {
                        target.file.workspace_path.replace('\\', "/")
                    };
                    let current = planned_files
                        .get(&path)
                        .or_else(|| original_files.get(&path))
                        .and_then(Option::as_deref);
                    let typed_checkpoint = planned_state
                        .ownership
                        .as_ref()
                        .and_then(|ownership| ownership.get(&target.file.depot_path));
                    let replacement = if target.file.action == "move" {
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked move without a repository.".to_owned(),
                            )
                        })?;
                        let moved_from = target.file.moved_from.as_deref().ok_or_else(|| {
                            MutationError::Git(format!(
                                "could not restore {}: moved file is missing movedFrom metadata.",
                                target.file.workspace_path
                            ))
                        })?;
                        let old_repo_path = {
                            let p = Path::new(moved_from);
                            if p.is_absolute() {
                                rel_repo_path(p, &repo_root)
                            } else {
                                moved_from.replace('\\', "/")
                            }
                        };
                        let old_bytes = repository
                            .read_head_worktree_form(&old_repo_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {moved_from} from HEAD: {error}"
                                ))
                            })?
                            .ok_or_else(|| {
                                MutationError::Git(format!(
                                    "could not restore {moved_from}: HEAD has no file content."
                                ))
                            })?;
                        if let Some(ownership) = planned_state.ownership.as_mut() {
                            ownership.remove(&target.file.depot_path);
                            if ownership.is_empty() {
                                planned_state.ownership = None;
                            }
                        }
                        if let Some(ownership) = planned_state.chunk_ownership.as_mut() {
                            drop_assignments(
                                ownership,
                                &target.file.depot_path,
                                &target.changelist,
                            );
                            if ownership.is_empty() {
                                planned_state.chunk_ownership = None;
                            }
                        }
                        let old_disk_path = repo_root.join(moved_from);
                        extra_planned_files.insert(old_disk_path, Some(old_bytes));
                        // If the move overwrote an existing tracked destination via `-f`,
                        // restore that destination from HEAD; otherwise remove it.
                        // On case-sensitive repos `Foo.txt` and `foo.txt` are distinct files,
                        // while on case-insensitive repos both ASCII and Unicode case-only
                        // renames share one physical directory slot.
                        let ignore_case = repository
                            .native_repository()
                            .config()
                            .ok()
                            .and_then(|config| config.get_bool("core.ignorecase").ok())
                            .unwrap_or(cfg!(any(windows, target_os = "macos")));
                        if move_revert_destination_is_distinct(
                            &repository_path,
                            &old_repo_path,
                            ignore_case,
                        ) {
                            repository
                                .read_head_worktree_form(&repository_path)
                                .map_err(|error| {
                                    MutationError::Git(format!(
                                        "could not inspect destination {} in HEAD: {error}",
                                        target.file.workspace_path
                                    ))
                                })?
                        } else {
                            None
                        }
                    } else if let Some(checkpoint) = typed_checkpoint {
                        if target.file.action != "edit" || target.file.file_type != "text" {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed ownership regions for {}: native revert requires a text edit",
                                target.file.depot_path
                            )));
                        }
                        if options.shelved_archive.is_some() {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: shelf cleanup cannot preserve ownership checkpoints",
                                target.file.depot_path
                            )));
                        }
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore typed text regions without a repository."
                                    .to_owned(),
                            )
                        })?;
                        let head = repository
                            .read_head_worktree_form(&repository_path)
                            .map_err(|error| MutationError::Git(error.to_string()))?
                            .ok_or_else(|| {
                                MutationError::Reconcile(format!(
                                    "unsupported typed text regions for {}: HEAD has no file content",
                                    target.file.depot_path
                                ))
                            })?;
                        let current = current.ok_or_else(|| MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        })?;
                        let regions = crate::chunks::resolve_typed_ownership_regions(
                            checkpoint, &head, current,
                        )
                        .map_err(|error| {
                            MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: {error}",
                                target.file.depot_path
                            ))
                        })?;
                        if regions.iter().any(|region| {
                            matches!(region, crate::chunks::Region::Edit { cl, .. } if cl != &target.changelist)
                        }) {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: native revert cannot yet rewrite a checkpoint with edits owned by another changelist",
                                target.file.depot_path
                            )));
                        }
                        if planned_state.changelists.iter().any(|(name, changelist)| {
                            name != &target.changelist
                                && changelist.files.iter().any(|file| {
                                    normalize_workspace_path(&file.depot_path)
                                        == normalize_workspace_path(&target.file.depot_path)
                                })
                        }) {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: native revert cannot yet consume a checkpoint opened by another changelist",
                                target.file.depot_path
                            )));
                        }
                        let replacement = crate::chunks::materialize_excluding_cl_blob(
                            &regions,
                            &target.changelist,
                        );
                        if let Some(ownership) = planned_state.ownership.as_mut() {
                            ownership.remove(&target.file.depot_path);
                            if ownership.is_empty() {
                                planned_state.ownership = None;
                            }
                        }
                        Some(replacement)
                    } else if target.file.action == "add" {
                        None
                    } else if target.file.action == "edit"
                        && target.file.file_type == "text"
                        && planned_state
                            .chunk_ownership
                            .as_ref()
                            .and_then(|ownership| ownership.get(&target.file.depot_path))
                            .is_some_and(|assignments| !assignments.is_empty())
                    {
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore chunked edit without a repository.".to_owned(),
                            )
                        })?;
                        let head = repository
                            .read_head_worktree_form(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not read HEAD for chunked revert of {}: {error}",
                                    target.file.workspace_path
                                ))
                            })?
                            .ok_or_else(|| {
                                MutationError::Git(format!(
                                    "could not restore {}: HEAD has no file content.",
                                    target.file.workspace_path
                                ))
                            })?;
                        let current = current.ok_or_else(|| MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        })?;
                        let assignments = planned_state
                            .chunk_ownership
                            .as_ref()
                            .and_then(|ownership| ownership.get(&target.file.depot_path))
                            .cloned()
                            .unwrap_or_default();
                        let replacement = crate::chunks::materialize_excluding_changelist_strict(
                            &head,
                            current,
                            &assignments,
                            &target.changelist,
                            DEFAULT_CHANGELIST,
                        )
                        .map_err(|unresolved_chunks| {
                            MutationError::Reconcile(format!(
                                "cannot safely revert {} for changelist '{}': chunk ownership is unresolved ({unresolved_chunks} unmatched chunk(s)); inspect `sd chunks` and re-assign with `sd chunk` before reverting",
                                target.file.workspace_path, target.changelist
                            ))
                        })?;
                        let assignments_empty =
                            if let Some(ownership) = planned_state.chunk_ownership.as_mut() {
                                drop_assignments(
                                    ownership,
                                    &target.file.depot_path,
                                    &target.changelist,
                                );
                                ownership.is_empty()
                            } else {
                                false
                            };
                        if assignments_empty {
                            planned_state.chunk_ownership = None;
                        }
                        Some(replacement)
                    } else if target.file.action == "edit" || target.file.action == "delete" {
                        let revision = target.file.have_rev.parse::<git2::Oid>().map_err(|_| {
                            MutationError::Git(format!(
                                "could not restore {}: invalid recorded revision '{}'.",
                                target.file.workspace_path, target.file.have_rev
                            ))
                        })?;
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked edit without a repository.".to_owned(),
                            )
                        })?;
                        let replacement = repository
                            .read_blob_worktree_form(revision, &repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {} from recorded revision {}: {error}",
                                    target.file.workspace_path, target.file.have_rev
                                ))
                            })?;
                        Some(replacement)
                    } else {
                        return Err(MutationError::Git(format!(
                            "cannot revert unsupported action '{}' for {}.",
                            target.file.action, target.file.workspace_path
                        )));
                    };
                    planned_files.insert(path, replacement);
                }

                let mut result_indices = std::collections::BTreeMap::<PathBuf, Vec<usize>>::new();
                let mut results = Vec::with_capacity(targets.len());
                for target in targets.iter().cloned() {
                    let path = repo_root.join(&target.file.workspace_path);
                    let index = results.len();
                    result_indices.entry(path.clone()).or_default().push(index);
                    results.push(workspace_ops::RevertResult {
                        target,
                        replacement: None,
                    });
                }
                for (path, indices) in &result_indices {
                    let mut replacement = planned_files.remove(path).ok_or_else(|| {
                        MutationError::Git(format!(
                            "could not determine planned replacement for {}.",
                            results[indices[0]].target.file.workspace_path
                        ))
                    })?;
                    let last_index = indices.len() - 1;
                    for (position, index) in indices.iter().copied().enumerate() {
                        results[index].replacement = if position == last_index {
                            replacement.take()
                        } else {
                            replacement.clone()
                        };
                    }
                }
                let original_files = original_files.into_iter().collect::<Vec<_>>();
                let mut final_disk_ops =
                    std::collections::BTreeMap::<PathBuf, Option<Vec<u8>>>::new();
                let mut prune_empty_parents_for = std::collections::BTreeSet::<PathBuf>::new();
                for (path, indices) in &result_indices {
                    if let Some(&first_index) = indices.first() {
                        final_disk_ops
                            .insert(path.clone(), results[first_index].replacement.clone());
                        if results[first_index].replacement.is_none()
                            && results[first_index].target.file.action == "move"
                        {
                            prune_empty_parents_for.insert(path.clone());
                        }
                    }
                }
                for (path, bytes) in extra_planned_files {
                    final_disk_ops.insert(path, bytes);
                }
                let rollback_files = original_files;
                let mut created_directories = Vec::new();
                // Remove deleted paths before writing restored paths so case-only renames
                // on case-insensitive filesystems restore the exact original casing.
                for (path, replacement) in &final_disk_ops {
                    if replacement.is_some() {
                        continue;
                    }
                    let result = match fs::remove_file(path) {
                        Ok(()) => {
                            if prune_empty_parents_for.contains(path) {
                                let mut current_dir = path.parent();
                                while let Some(dir) = current_dir {
                                    if dir == repo_root.as_path() || !dir.starts_with(&repo_root) {
                                        break;
                                    }
                                    if fs::remove_dir(dir).is_err() {
                                        break;
                                    }
                                    current_dir = dir.parent();
                                }
                            }
                            Ok(())
                        }
                        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
                        Err(source) => Err(source),
                    };
                    if let Err(source) = result {
                        Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source,
                        });
                    }
                }
                for (path, replacement) in &final_disk_ops {
                    let Some(bytes) = replacement else {
                        continue;
                    };
                    created_directories.extend(Self::missing_parent_directories(path));
                    let result = path
                        .parent()
                        .map(fs::create_dir_all)
                        .transpose()
                        .and_then(|_| fs::write(path, bytes));
                    if let Err(source) = result {
                        Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source,
                        });
                    }
                }
                state.ownership = planned_state.ownership;
                if let Err(error) =
                    workspace_ops::remove_reverted_files(&mut state, &targets, timestamp)
                {
                    Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                    return Err(MutationError::Workspace(error));
                }
                if let Err(error) = write_pending(&pending_path, &state) {
                    Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                    return Err(MutationError::Sidecar(error));
                }
                Ok(results)
            },
        ))
    }

    pub fn revert_submitted_change(
        &self,
        repo_root: &Path,
        repository: &GitRepository,
        clone_prefix: &str,
        target: git2::Oid,
        force: bool,
        timestamp: &str,
    ) -> Result<SubmittedRevertResult, WorkspaceStoreError> {
        self.revert_submitted_change_with_pending_writer(
            SubmittedRevertRequest {
                repo_root,
                repository,
                clone_prefix,
                target,
                force,
                timestamp,
            },
            sidecar::write_pending,
        )
    }

    fn revert_submitted_change_with_pending_writer<F>(
        &self,
        request: SubmittedRevertRequest<'_>,
        write_pending: F,
    ) -> Result<SubmittedRevertResult, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        let pending_path = self.pending_path();
        let counter_path = self.counter_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(request.timestamp);
        let repo_root = request.repo_root.to_path_buf();
        let repository = request.repository;
        let clone_prefix = request.clone_prefix.to_owned();
        let target = request.target;
        let force = request.force;
        let timestamp = request.timestamp.to_owned();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let pending_before = match fs::read(&pending_path) {
                    Ok(bytes) => Some(bytes),
                    Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                    Err(source) => {
                        return Err(MutationError::Filesystem {
                            path: pending_path.clone(),
                            source,
                        });
                    }
                };
                let counter_before = match fs::read(&counter_path) {
                    Ok(bytes) => Some(bytes),
                    Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                    Err(source) => {
                        return Err(MutationError::Filesystem {
                            path: counter_path.clone(),
                            source,
                        });
                    }
                };
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                let parents = repository
                    .commit_parents(target)
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let parent = match parents.as_slice() {
                    [] => {
                        return Err(MutationError::Git(format!(
                            "cannot revert initial commit {target} (no parent)."
                        )));
                    }
                    [parent] => *parent,
                    parents => {
                        return Err(MutationError::Git(format!(
                            "cannot revert merge commit {target} (has {} parents).",
                            parents.len()
                        )));
                    }
                };
                let head = repository
                    .head_commit()
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let diff = repository
                    .diff_commits(parent, target)
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let worktree_status = repository
                    .worktree_status()
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let opened =
                    workspace_ops::opened_files(&state, None).map_err(MutationError::Workspace)?;
                let mut inverses = Vec::new();
                for entry in diff {
                    let (path, action, parent_blob, target_blob) = match entry.status {
                        git2::Delta::Added => {
                            (entry.new_path, "delete", entry.old_oid, entry.new_oid)
                        }
                        git2::Delta::Deleted => {
                            (entry.old_path, "add", entry.old_oid, entry.new_oid)
                        }
                        git2::Delta::Modified => (
                            entry.new_path.or(entry.old_path),
                            "edit",
                            entry.old_oid,
                            entry.new_oid,
                        ),
                        git2::Delta::Typechange => (
                            entry.new_path.or(entry.old_path),
                            "edit",
                            entry.old_oid,
                            entry.new_oid,
                        ),
                        status => {
                            return Err(MutationError::Git(format!(
                                "unsupported submitted revert diff status {status:?}."
                            )));
                        }
                    };
                    let path = path.ok_or_else(|| {
                        MutationError::Git(format!(
                            "submitted revert diff status {:?} is missing its path.",
                            entry.status
                        ))
                    })?;
                    let normalized_path = normalize_workspace_path(&path);
                    if let Some(existing) = opened.iter().find(|opened| {
                        normalize_workspace_path(&opened.file.workspace_path) == normalized_path
                    }) {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - already opened for {} in change {}.",
                            existing.file.action, existing.changelist
                        )));
                    }
                    if worktree_status.iter().any(|entry| {
                        normalize_workspace_path(&entry.path) == normalized_path
                            && (!entry.staged.is_empty() || entry.conflicted)
                    }) {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - has staged changes in the git index."
                        )));
                    }
                    let parent_mode = repository
                        .read_file_mode_at(parent, &path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    let target_mode = repository
                        .read_file_mode_at(target, &path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    if [parent_mode, target_mode]
                        .into_iter()
                        .any(|mode| !matches!(mode, GitFileMode::Regular | GitFileMode::Missing))
                    {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - unsupported file mode or type for submitted revert."
                        )));
                    }
                    let worktree_mode = repository
                        .read_worktree_file_mode(&path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    if !matches!(worktree_mode, GitFileMode::Regular | GitFileMode::Missing) {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - unsupported file mode or type in working tree."
                        )));
                    }
                    let current_blob = repository
                        .lookup_blob_at(head, &path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    if !force && current_blob != target_blob {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - has been modified since change {target}."
                        )));
                    }
                    let absolute_path = repo_root.join(&path);
                    if action == "add" && fs::metadata(&absolute_path).is_ok() {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - path already exists in working tree; \
                             would overwrite untracked file."
                        )));
                    }
                    let replacement = match action {
                        "delete" => None,
                        "add" | "edit" => {
                            let _parent_blob = parent_blob.ok_or_else(|| {
                                MutationError::Git(format!("parent blob missing for {path}."))
                            })?;
                            Some(
                                repository
                                    .read_blob_worktree_form(_parent_blob, &path)
                                    .map_err(|error| MutationError::Git(error.to_string()))?,
                            )
                        }
                        _ => unreachable!(),
                    };
                    let before = match fs::read(&absolute_path) {
                        Ok(bytes) => Some(bytes),
                        Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                        Err(source) => {
                            return Err(MutationError::Filesystem {
                                path: absolute_path.clone(),
                                source,
                            });
                        }
                    };
                    inverses.push(SubmittedInverse {
                        path,
                        absolute_path,
                        action: action.to_owned(),
                        current_blob,
                        replacement,
                        before,
                    });
                }
                if inverses.is_empty() {
                    return Err(MutationError::Git(format!(
                        "change {target} has no files to revert."
                    )));
                }

                let mut sequence = counter_before
                    .as_deref()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .and_then(|value| value.trim().parse::<u64>().ok())
                    .filter(|value| *value >= 1)
                    .unwrap_or(1);
                let changelist = loop {
                    let candidate = format!("{clone_prefix}.{sequence}");
                    if !state.changelists.contains_key(&candidate) {
                        break candidate;
                    }
                    sequence = sequence.checked_add(1).ok_or_else(|| {
                        MutationError::Git("changelist counter exhausted.".to_owned())
                    })?;
                };
                let next_sequence = sequence.checked_add(1).ok_or_else(|| {
                    MutationError::Git("changelist counter exhausted.".to_owned())
                })?;
                let next_counter = format!("{next_sequence}\n");
                if let Err(source) = fs::write(&counter_path, next_counter.as_bytes()) {
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    return Err(MutationError::Filesystem {
                        path: counter_path.clone(),
                        source,
                    });
                }

                let description = format!("Revert of change {target}.");
                if let Err(error) = workspace_ops::create_changelist(
                    &mut state,
                    &changelist,
                    &description,
                    &timestamp,
                ) {
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    return Err(MutationError::Workspace(error));
                }
                let Some(changelist_state) = state.changelists.get_mut(&changelist) else {
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    return Err(MutationError::Workspace(
                        WorkspaceOpError::MissingChangelist(changelist.clone()),
                    ));
                };
                for inverse in &inverses {
                    changelist_state.files.push(OpenedFile {
                        workspace_path: inverse.path.clone(),
                        depot_path: format!("//depot/{}", inverse.path),
                        action: inverse.action.clone(),
                        file_type: "text".to_owned(),
                        have_rev: inverse
                            .current_blob
                            .map_or_else(|| "0".to_owned(), |oid| oid.to_string()),
                        opened_at: timestamp.clone(),
                        auto: None,
                        moved_from: None,
                    });
                }
                changelist_state.updated_at = timestamp.clone();

                let original_files = inverses
                    .iter()
                    .map(|inverse| (inverse.absolute_path.clone(), inverse.before.clone()))
                    .collect::<Vec<_>>();
                let mut created_directories = Vec::new();
                for inverse in &inverses {
                    let result = match &inverse.replacement {
                        Some(bytes) => {
                            let missing_directories =
                                Self::missing_parent_directories(&inverse.absolute_path);
                            if let Some(parent) = inverse.absolute_path.parent() {
                                if let Err(source) = fs::create_dir_all(parent) {
                                    created_directories.extend(missing_directories);
                                    Self::restore_files_and_directories(
                                        &original_files,
                                        &created_directories,
                                    )?;
                                    Self::restore_files(&[(
                                        counter_path.clone(),
                                        counter_before.clone(),
                                    )])?;
                                    return Err(MutationError::Filesystem {
                                        path: inverse.absolute_path.clone(),
                                        source,
                                    });
                                }
                            }
                            for directory in missing_directories {
                                if !created_directories.contains(&directory) {
                                    created_directories.push(directory);
                                }
                            }
                            fs::write(&inverse.absolute_path, bytes)
                        }
                        None => match fs::remove_file(&inverse.absolute_path) {
                            Ok(()) => Ok(()),
                            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
                            Err(source) => Err(source),
                        },
                    };
                    if let Err(source) = result {
                        Self::restore_files_and_directories(&original_files, &created_directories)?;
                        Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                        return Err(MutationError::Filesystem {
                            path: inverse.absolute_path.clone(),
                            source,
                        });
                    }
                }
                if let Err(error) = write_pending(&pending_path, &state) {
                    Self::restore_files_and_directories(&original_files, &created_directories)?;
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    Self::restore_files(&[(pending_path.clone(), pending_before.clone())])?;
                    return Err(MutationError::Sidecar(error));
                }

                Ok(SubmittedRevertResult {
                    changelist,
                    target: target.to_string(),
                    paths: inverses.into_iter().map(|inverse| inverse.path).collect(),
                })
            },
        ))
    }

    pub fn submit_added_files(
        &self,
        changelist: &str,
        paths: &[String],
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::remove_submitted_files(state, changelist, paths, timestamp)
        })
    }

    pub fn submit_added_files_with_consumed_siblings(
        &self,
        changelist: &str,
        paths: &[String],
        consumed_sibling_paths: &[String],
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::remove_submitted_files_with_consumed_siblings(
                state,
                changelist,
                paths,
                consumed_sibling_paths,
                timestamp,
            )
        })
    }

    pub fn record_submitted_head(
        &self,
        head: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        let lock_path = self.lock_path();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::submit(),
            || self.record_submitted_head_unlocked(head, timestamp),
        ))
    }

    fn record_submitted_head_unlocked(
        &self,
        head: &str,
        timestamp: &str,
    ) -> Result<(), MutationError> {
        let state_path = self.paths.state_path(&self.worktree);
        let (mut state, _) = sidecar::read_state_strict(
            &state_path,
            WorkspaceState {
                version: STATE_VERSION,
                last_known_head: None,
                last_reconcile_at: None,
                stale_checkout: None,
            },
        )
        .map_err(MutationError::Sidecar)?;
        state.last_known_head = Some(head.to_owned());
        state.last_reconcile_at = Some(timestamp.to_owned());
        sidecar::write_state(&state_path, &state).map_err(MutationError::Sidecar)?;
        Ok(())
    }

    pub fn open_file(
        &self,
        changelist: &str,
        file: OpenedFile,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::open_file(state, changelist, file, timestamp)
        })
    }

    fn restore_files(files: &[(PathBuf, Option<Vec<u8>>)]) -> Result<(), MutationError> {
        for (path, bytes) in files {
            match bytes {
                Some(bytes) => {
                    fs::write(path, bytes).map_err(|source| MutationError::Filesystem {
                        path: path.clone(),
                        source,
                    })?;
                }
                None => match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                    Err(source) => {
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source,
                        });
                    }
                },
            }
        }
        Ok(())
    }

    fn missing_parent_directories(path: &Path) -> Vec<PathBuf> {
        let mut missing = Vec::new();
        let mut current = path.parent();
        while let Some(directory) = current {
            if directory.exists() {
                break;
            }
            missing.push(directory.to_path_buf());
            current = directory.parent();
        }
        missing
    }

    fn restore_files_and_directories(
        files: &[(PathBuf, Option<Vec<u8>>)],
        directories: &[PathBuf],
    ) -> Result<(), MutationError> {
        Self::restore_files(files)?;
        let mut ordered_directories = directories.to_vec();
        ordered_directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        for directory in ordered_directories {
            match fs::remove_dir(&directory) {
                Ok(()) => {}
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(MutationError::Filesystem {
                        path: directory,
                        source,
                    });
                }
            }
        }
        Ok(())
    }

    pub fn reopen_file(
        &self,
        workspace_path: &str,
        destination: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::reopen_file(state, workspace_path, destination, timestamp)
        })
    }

    pub fn assign_file(
        &self,
        workspace_path: &str,
        destination: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files(&[workspace_path.to_owned()], destination, timestamp)
    }

    pub fn assign_files(
        &self,
        workspace_paths: &[String],
        destination: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_from_source(workspace_paths, destination, None, timestamp)
    }

    pub fn assign_files_from_source(
        &self,
        workspace_paths: &[String],
        destination: &str,
        source: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_with_options(workspace_paths, destination, source, None, timestamp)
    }

    pub fn assign_files_with_description(
        &self,
        workspace_paths: &[String],
        destination: &str,
        description: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_with_options(workspace_paths, destination, None, description, timestamp)
    }

    fn assign_files_with_options(
        &self,
        workspace_paths: &[String],
        destination: &str,
        source: Option<&str>,
        description: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        if workspace_paths.is_empty() {
            return Err(WorkspaceStoreError::Workspace(
                WorkspaceOpError::AssignRequiresFiles,
            ));
        }

        self.validate_assign_git_paths(workspace_paths)?;
        self.mutate(timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            if let Some(source) = source {
                let selected = state
                    .changelists
                    .get(source)
                    .ok_or_else(|| WorkspaceOpError::MissingChangelist(source.to_owned()))?;
                for workspace_path in workspace_paths {
                    let normalized = normalize_workspace_path(workspace_path);
                    if !selected
                        .files
                        .iter()
                        .any(|file| normalize_workspace_path(&file.workspace_path) == normalized)
                    {
                        return Err(WorkspaceOpError::FileNotInSourceChangelist {
                            path: workspace_path.clone(),
                            source: source.to_owned(),
                        });
                    }
                }
            }
            let mut assigned_any = false;
            for workspace_path in workspace_paths {
                assigned_any |= workspace_ops::assign_file_from_source(
                    state,
                    workspace_path,
                    destination,
                    source,
                    timestamp,
                )?;
            }
            if assigned_any {
                if let Some(description) = description {
                    workspace_ops::reword_changelist(state, destination, description, timestamp)?;
                }
            }
            Ok(())
        })
    }

    fn validate_assign_git_paths(&self, paths: &[String]) -> Result<(), WorkspaceStoreError> {
        let Some(root) = &self.repository_root else {
            return Ok(());
        };
        let repository = GitRepository::discover(root)
            .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?;
        let head_paths = if repository.info().head.is_some() {
            repository
                .list_tree(
                    repository
                        .head_commit()
                        .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?,
                )
                .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?
                .into_iter()
                .map(|entry| entry.path)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let index_paths = repository
            .list_index_entries()
            .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        for path in paths {
            let relative = if Path::new(path).is_absolute() {
                rel_repo_path(Path::new(path), root)
            } else {
                path.replace('\\', "/")
            };
            let folded = normalize_workspace_path(&relative);
            for candidates in [&head_paths, &index_paths] {
                let matching = candidates
                    .iter()
                    .filter(|candidate| normalize_workspace_path(candidate) == folded)
                    .collect::<std::collections::BTreeSet<_>>();
                if matching.len() > 1 {
                    return Err(WorkspaceStoreError::Git(format!(
                        "multiple Git paths match '{path}'"
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn assign_chunk(
        &self,
        request: ChunkAssignmentRequest<'_>,
    ) -> Result<ChunkView, WorkspaceStoreError> {
        self.assign_chunk_from_source(request, None)
    }

    pub fn assign_chunk_from_source(
        &self,
        request: ChunkAssignmentRequest<'_>,
        source: Option<&str>,
    ) -> Result<ChunkView, WorkspaceStoreError> {
        self.mutate(request.timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            if let Some(source) = source {
                Self::check_chunk_source(state, &request, source)?;
            }
            if !state.changelists.contains_key(request.changelist) {
                workspace_ops::create_changelist(state, request.changelist, "", request.timestamp)?;
            }
            workspace_ops::assign_chunk(state, request)
        })
    }

    fn check_chunk_source(
        state: &crate::sidecar::PendingState,
        request: &ChunkAssignmentRequest<'_>,
        source: &str,
    ) -> Result<(), WorkspaceOpError> {
        let selected = state
            .changelists
            .get(source)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(source.to_owned()))?;
        if !selected
            .files
            .iter()
            .any(|file| file.depot_path == request.depot_path)
        {
            return Err(WorkspaceOpError::FileNotInSourceChangelist {
                path: request.depot_path.to_owned(),
                source: source.to_owned(),
            });
        }
        let chunk = workspace_ops::chunk_for_file(
            state,
            request.depot_path,
            request.head,
            request.work,
            request.index,
            request.fallback_cl,
        )?;
        if chunk.cl != source && chunk.cl != request.fallback_cl {
            return Err(WorkspaceOpError::FileNotInSourceChangelist {
                path: request.depot_path.to_owned(),
                source: source.to_owned(),
            });
        }
        Ok(())
    }

    pub fn assign_chunks(
        &self,
        depot_path: &str,
        head: &[u8],
        work: &[u8],
        changelist: &str,
        fallback_cl: &str,
        timestamp: &str,
    ) -> Result<usize, WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            workspace_ops::assign_chunks(
                state,
                depot_path,
                head,
                work,
                changelist,
                fallback_cl,
                timestamp,
            )
        })
    }

    pub fn unassign_chunk(
        &self,
        depot_path: &str,
        head: &[u8],
        work: &[u8],
        index: usize,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.unassign_chunk_from_source(depot_path, head, work, index, None, timestamp)
    }

    pub fn unassign_chunk_from_source(
        &self,
        depot_path: &str,
        head: &[u8],
        work: &[u8],
        index: usize,
        source: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            if let Some(source) = source {
                Self::check_chunk_source(
                    state,
                    &ChunkAssignmentRequest {
                        depot_path,
                        head,
                        work,
                        index,
                        changelist: crate::workspace::DEFAULT_CHANGELIST,
                        fallback_cl: crate::workspace::DEFAULT_CHANGELIST,
                        timestamp,
                    },
                    source,
                )?;
            }
            workspace_ops::unassign_chunk(state, depot_path, head, work, index, timestamp)
        })
    }

    pub fn repair_missing_workspace_opened(
        &self,
        repository: &crate::git_engine::GitRepository,
        timestamp: &str,
    ) -> Result<MissingWorkspaceOpenedRepairResult, WorkspaceStoreError> {
        self.mutate_workspace_repair(timestamp, |state| {
            crate::workspace_repair::repair_state(state, repository, timestamp)
        })
    }

    pub fn reclaim_completed_ownership_transition<F>(&self, verify: F) -> Result<String, String>
    where
        F: FnOnce(&crate::sidecar::OwnershipTransition) -> Result<(), String>,
    {
        let pending_path = self.pending_path();
        locks::run_guarded(self.lock_path(), locks::LockOptions::default(), || {
            if !pending_path.exists() {
                return Err(format!(
                    "missing pending state at {}",
                    pending_path.display()
                ));
            }
            let (mut state, _) = sidecar::read_pending(&pending_path, default_pending_state(""))
                .map_err(|error| error.to_string())?;
            let transition = state
                .transition
                .as_ref()
                .ok_or_else(|| "ownership transition changed before recovery".to_owned())?;
            verify(transition)?;
            let operation_id = transition.operation_id.clone();
            state.transition = None;
            sidecar::write_pending(&pending_path, &state).map_err(|error| error.to_string())?;
            Ok(operation_id)
        })
        .map_err(|error| error.to_string())
    }
}

fn move_revert_destination_is_distinct(destination: &str, source: &str, ignore_case: bool) -> bool {
    !crate::workspace::same_workspace_path_for_case_mode(destination, source, ignore_case)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shelf::{ShelfAction, ShelfFileType, ShelfMetadata};
    use crate::sidecar::{self, ChunkAssignment, PENDING_VERSION};
    use crate::test_support::{Required, RequiredErr};
    use crate::workspace::DEFAULT_CHANGELIST;
    use git2::{Repository, Signature};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_store(name: &str) -> (WorkspaceStore, PathBuf) {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("soda-workspace-store-{name}-{id}"));
        if root.exists() {
            fs::remove_dir_all(&root).required("remove previous test workspace");
        }
        fs::create_dir_all(&root).required("create test workspace");
        (
            WorkspaceStore::new(WorkspacePaths::new(&root), "main"),
            root,
        )
    }

    fn opened_file() -> OpenedFile {
        OpenedFile {
            workspace_path: "src/main.rs".to_owned(),
            depot_path: "//depot/src/main.rs".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "2026-09-11T17:00:00.000Z".to_owned(),
            auto: None,
            moved_from: None,
        }
    }

    fn remove_test_workspace(root: PathBuf) {
        fs::remove_dir_all(root).required("remove test workspace");
    }

    fn shelved_binary_addition_fixture(
        name: &str,
    ) -> (
        WorkspaceStore,
        PathBuf,
        PathBuf,
        OpenedFile,
        Vec<u8>,
        ShelfArchive,
    ) {
        let (store, root) = test_store(name);
        let repo_root = root.join("repo");
        let mut file = opened_file();
        file.workspace_path = "src/addition.bin".to_owned();
        file.depot_path = "//depot/src/addition.bin".to_owned();
        file.action = "add".to_owned();
        file.file_type = "binary".to_owned();
        file.have_rev = "0".to_owned();
        file.auto = Some(false);
        let original = b"\0shelved binary addition\xff".to_vec();
        fs::create_dir_all(repo_root.join("src")).required("create addition directory");
        fs::write(repo_root.join(&file.workspace_path), &original)
            .required("write binary addition");
        store
            .create_changelist("shelf", "Shelf cleanup fixture", "fixture-created")
            .required("create shelf fixture changelist");
        store
            .open_file("shelf", file.clone(), "addition-opened")
            .required("open binary addition");
        assert_eq!(
            store
                .read("read addition ownership")
                .required("read saved addition ownership")
                .changelists["shelf"]
                .files[0]
                .auto,
            Some(false)
        );
        let archive = ShelfArchive::new(
            ShelfMetadata::new("soda:0", "soda", "SODA-CLIENT", 0, vec!["shelf".to_owned()]),
            vec![ShelfFileRecord::new(
                ShelfAction::Add,
                ShelfFileType::Binary,
                file.depot_path.clone(),
                Some(original.clone()),
                None,
            )],
        );
        (store, root, repo_root, file, original, archive)
    }

    #[test]
    fn shelved_cleanup_rejects_changed_addition_without_mutating_bytes() {
        let (store, root, repo_root, file, _, archive) =
            shelved_binary_addition_fixture("shelf-changed-addition");
        let addition_path = repo_root.join(&file.workspace_path);
        let current = b"\0changed after publication\xfe".to_vec();
        fs::write(&addition_path, &current).required("change addition after publication");
        let pending_before =
            fs::read(store.pending_path()).required("read pending before changed cleanup");

        let error = match store.revert_opened_files_with_options(
            &repo_root,
            &[],
            Some("shelf"),
            PendingRevertOptions {
                all: true,
                shelved_archive: Some(&archive),
            },
            "cleanup",
            sidecar::write_pending,
        ) {
            Ok(_) => panic!("changed addition should not be cleared"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("changed since shelf publication"),
            "{error}"
        );
        assert_eq!(
            fs::read(&addition_path).required("read unchanged current addition"),
            current
        );
        assert_eq!(
            fs::read(store.pending_path()).required("read unchanged pending bytes"),
            pending_before
        );
        remove_test_workspace(root);
    }

    #[test]
    fn shelved_cleanup_rolls_back_addition_when_pending_write_fails() {
        let (store, root, repo_root, file, original, archive) =
            shelved_binary_addition_fixture("shelf-addition-rollback");
        let addition_path = repo_root.join(&file.workspace_path);
        let pending_before =
            fs::read(store.pending_path()).required("read pending before rollback");
        let intermediate = b"intermediate bytes from failing writer".to_vec();
        let result = store.revert_opened_files_with_options(
            &repo_root,
            &[],
            Some("shelf"),
            PendingRevertOptions {
                all: true,
                shelved_archive: Some(&archive),
            },
            "cleanup-failure",
            |pending_path, _state| {
                fs::write(&addition_path, &intermediate)
                    .required("write intermediate addition bytes");
                Err(SidecarError::Write {
                    path: pending_path.to_path_buf(),
                    source: Box::new(io::Error::other("injected pending write failure")),
                })
            },
        );

        assert!(matches!(
            result,
            Err(WorkspaceStoreError::Sidecar(SidecarError::Write { .. }))
        ));
        assert_eq!(
            fs::read(&addition_path).required("read rolled back addition"),
            original
        );
        assert_eq!(
            fs::read(store.pending_path()).required("read rolled back pending bytes"),
            pending_before
        );
        remove_test_workspace(root);
    }

    fn commit_index(repository: &Repository, message: &str) -> git2::Oid {
        let mut index = repository.index().required("read test index");
        let tree_id = index.write_tree().required("write test tree");
        index.write().required("write test index");
        let tree = repository.find_tree(tree_id).required("find test tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let commit = match repository.head() {
            Ok(head) => {
                let parent = head.peel_to_commit().required("find test parent commit");
                repository
                    .commit(
                        Some("HEAD"),
                        &signature,
                        &signature,
                        message,
                        &tree,
                        &[&parent],
                    )
                    .required("create test commit")
            }
            Err(_) => repository
                .commit(Some("HEAD"), &signature, &signature, message, &tree, &[])
                .required("create initial test commit"),
        };
        commit
    }

    #[test]
    fn typescript_ownership_state_blocks_native_chunk_mutation() {
        let (store, root) = test_store("typescript-ownership-guard");
        let mut state = store
            .read("2026-11-15T20:42:00.000Z")
            .required("read defaults");
        let mut ownership = BTreeMap::new();
        let unresolved = crate::sidecar::UnresolvedFileCheckpoint {
            base_identity: None,
            base: None,
            work: None,
            claims: vec![crate::sidecar::OwnershipClaim {
                id: "claim-1".to_owned(),
                cl: "feature".to_owned(),
            }],
            archive: None,
            revision: String::new(),
        };
        let unresolved = crate::sidecar::OwnershipCheckpoint::UnresolvedFile(unresolved);
        let revision = unresolved
            .digest()
            .required("compute unresolved checkpoint revision");
        let unresolved = match unresolved {
            crate::sidecar::OwnershipCheckpoint::UnresolvedFile(mut unresolved) => {
                unresolved.revision = revision;
                crate::sidecar::OwnershipCheckpoint::UnresolvedFile(unresolved)
            }
            crate::sidecar::OwnershipCheckpoint::Text(_) => unreachable!(),
        };
        ownership.insert("//depot/src/main.rs".to_owned(), unresolved);
        state.ownership = Some(ownership);
        sidecar::write_pending(&store.pending_path(), &state)
            .required("write TypeScript ownership state");

        let error = store
            .assign_chunk(ChunkAssignmentRequest {
                depot_path: "//depot/src/main.rs",
                head: b"a\n",
                work: b"A\n",
                index: 0,
                changelist: "feature",
                fallback_cl: DEFAULT_CHANGELIST,
                timestamp: "guarded",
            })
            .required_err("native chunk mutation must fail for TypeScript ownership");

        assert!(
            error
                .to_string()
                .contains("TypeScript ownership state requires the native ownership semantic port"),
            "unexpected guard error: {error}"
        );
        remove_test_workspace(root);
    }

    #[test]
    fn typescript_ownership_state_blocks_native_file_assignment() {
        let (store, root) = test_store("typescript-file-assign-guard");
        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
            .required("open file");
        let mut state = store
            .read("2026-11-15T20:42:00.000Z")
            .required("read defaults");
        let unresolved = crate::sidecar::OwnershipCheckpoint::UnresolvedFile(
            crate::sidecar::UnresolvedFileCheckpoint {
                base_identity: None,
                base: None,
                work: None,
                claims: vec![crate::sidecar::OwnershipClaim {
                    id: "claim-1".to_owned(),
                    cl: "feature".to_owned(),
                }],
                archive: None,
                revision: String::new(),
            },
        );
        let revision = unresolved
            .digest()
            .required("compute unresolved checkpoint revision");
        let unresolved = match unresolved {
            crate::sidecar::OwnershipCheckpoint::UnresolvedFile(mut unresolved) => {
                unresolved.revision = revision;
                crate::sidecar::OwnershipCheckpoint::UnresolvedFile(unresolved)
            }
            crate::sidecar::OwnershipCheckpoint::Text(_) => unreachable!(),
        };
        state.ownership = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            unresolved,
        )]));
        sidecar::write_pending(&store.pending_path(), &state)
            .required("write TypeScript ownership state");
        let before = fs::read(store.pending_path()).required("read pending after guard setup");

        let error = store
            .assign_file("src/main.rs", "feature", "guarded")
            .required_err("native file assignment must fail for TypeScript ownership");
        assert!(
            error
                .to_string()
                .contains("TypeScript ownership state requires the native ownership semantic port"),
            "unexpected guard error: {error}"
        );
        assert_eq!(
            fs::read(store.pending_path()).required("read pending after rejection"),
            before
        );
        remove_test_workspace(root);
    }

    #[test]
    fn missing_pending_loads_defaults_and_persists_all_workspace_operations() {
        let (store, root) = test_store("positive");
        let state = store
            .read("2026-09-11T17:00:00.000Z")
            .required("read defaults");
        assert_eq!(state.version, PENDING_VERSION);
        assert!(state.changelists.contains_key(DEFAULT_CHANGELIST));
        assert!(!store.pending_path().exists());

        store
            .create_changelist("feature", "Feature work", "created")
            .required("create changelist");
        store
            .open_file("feature", opened_file(), "opened")
            .required("open file");
        store
            .reopen_file("src/main.rs", DEFAULT_CHANGELIST, "reopened")
            .required("reopen file");

        let head = b"a\nb\nc\n";
        let work = b"A\nb\nC\n";
        let request = ChunkAssignmentRequest {
            depot_path: "//depot/src/main.rs",
            head,
            work,
            index: 0,
            changelist: "feature",
            fallback_cl: DEFAULT_CHANGELIST,
            timestamp: "assigned",
        };
        assert_eq!(
            store.assign_chunk(request).required("assign one chunk").cl,
            "feature"
        );
        assert_eq!(
            store
                .assign_chunks(
                    "//depot/src/main.rs",
                    head,
                    work,
                    "feature",
                    DEFAULT_CHANGELIST,
                    "assigned-all",
                )
                .required("assign all chunks"),
            2
        );
        store
            .unassign_chunk("//depot/src/main.rs", head, work, 0, "unassigned")
            .required("unassign one chunk");

        let state = store
            .read("ignored-for-existing-file")
            .required("read persisted state");
        assert_eq!(
            state.changelists[DEFAULT_CHANGELIST].files[0].workspace_path,
            "src/main.rs"
        );
        assert_eq!(
            state
                .chunk_ownership
                .as_ref()
                .required("remaining chunk ownership")["//depot/src/main.rs"]
                .len(),
            1
        );
        remove_test_workspace(root);
    }

    #[test]
    fn assign_file_persists_target_creation_and_normalized_move() {
        let (store, root) = test_store("assign-file");
        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
            .required("open file");

        store
            .assign_file(r"src\main.rs", "feature", "assigned")
            .required("assign file");

        let state = store.read("ignored").required("read assigned state");
        assert_eq!(state.changelists[DEFAULT_CHANGELIST].files.len(), 0);
        assert_eq!(state.changelists["feature"].files.len(), 1);
        assert_eq!(
            state.changelists["feature"].files[0].workspace_path,
            "src/main.rs"
        );
        assert_eq!(state.changelists["feature"].files[0].auto, Some(false));
        assert_eq!(state.changelists["feature"].updated_at, "assigned");
        remove_test_workspace(root);
    }

    #[test]
    fn assign_files_moves_two_opened_files_in_one_batch() {
        let (store, root) = test_store("assign-files-success");
        let mut second_file = opened_file();
        second_file.workspace_path = "src/lib.rs".to_owned();
        second_file.depot_path = "//depot/src/lib.rs".to_owned();

        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened-first")
            .required("open first file");
        store
            .open_file(DEFAULT_CHANGELIST, second_file, "opened-second")
            .required("open second file");

        let paths = vec!["src/main.rs".to_owned(), "src/lib.rs".to_owned()];
        store
            .assign_files(&paths, "feature", "assigned")
            .required("assign files");

        let state = store.read("ignored").required("read assigned files");
        assert_eq!(state.changelists[DEFAULT_CHANGELIST].files.len(), 0);
        assert_eq!(
            state.changelists["feature"]
                .files
                .iter()
                .map(|file| file.workspace_path.as_str())
                .collect::<Vec<_>>(),
            vec!["src/main.rs", "src/lib.rs"]
        );
        remove_test_workspace(root);
    }

    #[test]
    fn assign_files_rejects_unopened_member_without_mutating_pending_state() {
        let (store, root) = test_store("assign-files-rejected");
        let mut second_file = opened_file();
        second_file.workspace_path = "src/lib.rs".to_owned();
        second_file.depot_path = "//depot/src/lib.rs".to_owned();

        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened-first")
            .required("open first file");
        store
            .open_file(DEFAULT_CHANGELIST, second_file, "opened-second")
            .required("open second file");
        let before_bytes = fs::read(store.pending_path()).required("read pending before rejection");
        let before_state = store
            .read("ignored")
            .required("read state before rejection");

        let paths = vec!["src/main.rs".to_owned(), "src/missing.rs".to_owned()];
        let result = store.assign_files(&paths, "feature", "rejected");
        assert!(matches!(
            result,
            Err(WorkspaceStoreError::Workspace(
                WorkspaceOpError::FileNotOpened(path)
            )) if path == "src/missing.rs"
        ));
        assert_eq!(
            fs::read(store.pending_path()).required("read pending after rejection"),
            before_bytes
        );
        assert_eq!(
            store.read("ignored").required("read state after rejection"),
            before_state
        );
        let result = store.assign_files_with_description(
            &paths,
            "feature",
            Some("Rejected description"),
            "rejected-description",
        );
        assert!(matches!(
            result,
            Err(WorkspaceStoreError::Workspace(
                WorkspaceOpError::FileNotOpened(path)
            )) if path == "src/missing.rs"
        ));
        assert_eq!(
            store
                .read("ignored")
                .required("read state after description rejection"),
            before_state
        );
        assert_eq!(
            fs::read(store.pending_path()).required("read pending after description rejection"),
            before_bytes
        );
        remove_test_workspace(root);
    }

    #[test]
    fn assign_aliases_source_selection_preserves_other_partial_owner() {
        let (store, root) = test_store("assign-source-partial");
        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
            .required("open partial");
        let mut state = store.read("seed").required("read pending");
        workspace_ops::create_changelist(&mut state, "selected", "", "opened")
            .required("create selected source");
        state.changelists["selected"].files.push(opened_file());
        let assignment = crate::chunks::ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: DEFAULT_CHANGELIST.to_owned(),
            sig: None,
        };
        state.chunk_ownership = Some(std::collections::BTreeMap::from([(
            opened_file().depot_path,
            vec![assignment.clone()],
        )]));
        sidecar::write_pending(&store.pending_path(), &state).required("seed source owners");
        store
            .assign_files_from_source(
                &["src/main.rs".to_owned()],
                "target",
                Some("selected"),
                "assigned",
            )
            .required("assign selected source");
        let after = store.read("read").required("read assigned state");
        let observed = (
            after
                .changelists
                .iter()
                .filter(|(_, change)| !change.files.is_empty())
                .map(|(name, _)| name.clone())
                .collect::<std::collections::BTreeSet<_>>(),
            after.chunk_ownership,
        );
        remove_test_workspace(root);
        assert_eq!(
            observed,
            (
                std::collections::BTreeSet::from([
                    DEFAULT_CHANGELIST.to_owned(),
                    "target".to_owned()
                ]),
                Some(std::collections::BTreeMap::from([(
                    opened_file().depot_path,
                    vec![assignment]
                )])),
            )
        );
    }

    #[test]
    fn assign_aliases_existing_target_updates_description() {
        let (store, root) = test_store("assign-alias-description");
        store
            .create_changelist("target", "", "opened")
            .required("create target");
        store
            .open_file("target", opened_file(), "opened")
            .required("open target");
        let mut pending = store.read("read").required("read pending");
        workspace_ops::create_changelist(&mut pending, "legacy", "", "opened")
            .required("create legacy owner");
        let mut alias = opened_file();
        alias.workspace_path = r"src\main.rs".to_owned();
        pending.changelists["legacy"].files.push(alias);
        sidecar::write_pending(&store.pending_path(), &pending).required("seed legacy pending");

        store
            .assign_files_with_description(
                &["src/main.rs".to_owned()],
                "target",
                Some("Merged ownership"),
                "assigned",
            )
            .required("assign aliases");
        let after = store.read("read").required("read assigned state");
        let observed = (
            after.changelists["target"].description.clone(),
            after
                .changelists
                .values()
                .flat_map(|change| change.files.iter())
                .count(),
        );
        remove_test_workspace(root);
        assert_eq!(observed, ("Merged ownership".to_owned(), 1));
    }

    #[cfg(windows)]
    #[test]
    fn assign_aliases_git_collision_reports_error_and_preserves_pending() {
        let (store, root) = test_store("assign-git-collision");
        let git_root = root.join("repo");
        let repository = Repository::init(&git_root).required("initialize Git fixture");
        let blob = repository.blob(b"same bytes\n").required("write blob");
        let mut builder = repository.treebuilder(None).required("create tree");
        builder
            .insert("Case.txt", blob, 0o100644)
            .required("insert first exact Git path");
        builder
            .insert("case.txt", blob, 0o100644)
            .required("insert second exact Git path");
        let tree_id = builder.write().required("write tree");
        let tree = repository.find_tree(tree_id).required("read tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "case collision",
                &tree,
                &[],
            )
            .required("commit fixture");
        let store = store.with_repository(&git_root);
        let mut file = opened_file();
        file.workspace_path = "Case.txt".to_owned();
        file.depot_path = "//depot/Case.txt".to_owned();
        file.have_rev = blob.to_string();
        store
            .open_file(DEFAULT_CHANGELIST, file, "opened")
            .required("open file");
        let before = fs::read(store.pending_path()).required("read before");

        let result = store
            .assign_file("Case.txt", "target", "assigned")
            .map_err(|e| e.to_string());
        let after = fs::read(store.pending_path()).required("read after");
        drop(tree);
        drop(builder);
        drop(repository);
        remove_test_workspace(root);
        assert_eq!(
            (result, after),
            (
                Err("multiple Git paths match 'Case.txt'".to_owned()),
                before
            )
        );
    }

    #[test]
    #[cfg(windows)]
    fn assign_git_identity_checks_index_and_accepts_case_only_rename() {
        let (store, root) = test_store("assign-index-identity");
        let git_root = root.join("repo");
        let repository = Repository::init(&git_root).required("initialize Git fixture");
        let blob = repository.blob(b"same bytes\n").required("write blob");
        let mut builder = repository.treebuilder(None).required("create tree");
        builder
            .insert("Case.txt", blob, 0o100644)
            .required("insert HEAD path");
        let head_tree_id = builder.write().required("write HEAD tree");
        let head_tree = repository
            .find_tree(head_tree_id)
            .required("read HEAD tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "index identity",
                &head_tree,
                &[],
            )
            .required("commit fixture");
        builder
            .insert("case.txt", blob, 0o100644)
            .required("insert colliding index path");
        let collision_tree_id = builder.write().required("write colliding tree");
        let collision_tree = repository
            .find_tree(collision_tree_id)
            .required("read colliding tree");
        let mut index = repository.index().required("open index");
        index
            .read_tree(&collision_tree)
            .required("seed colliding index");
        index.write().required("write colliding index");
        let store = store.with_repository(&git_root);
        let mut file = opened_file();
        file.workspace_path = "Case.txt".to_owned();
        file.depot_path = "//depot/Case.txt".to_owned();
        file.have_rev = blob.to_string();
        store
            .open_file(DEFAULT_CHANGELIST, file, "opened")
            .required("open file");
        let before = fs::read(store.pending_path()).required("read before");
        let rejected = store
            .assign_files(&["Case.txt".to_owned()], "target", "assigned")
            .map_err(|error| error.to_string());
        let after_rejection = fs::read(store.pending_path()).required("read rejected pending");
        builder
            .remove("Case.txt")
            .required("create case-only rename");
        let renamed_tree_id = builder.write().required("write renamed tree");
        let renamed_tree = repository
            .find_tree(renamed_tree_id)
            .required("read renamed tree");
        index
            .read_tree(&renamed_tree)
            .required("seed renamed index");
        index.write().required("write renamed index");
        store
            .assign_file("Case.txt", "target", "assigned")
            .required("assign renamed file");
        let assigned = store.read("read").required("read assigned file");
        let observed = (
            rejected,
            after_rejection,
            assigned.changelists["target"].files[0].auto,
        );
        drop(index);
        drop(renamed_tree);
        drop(collision_tree);
        drop(head_tree);
        drop(builder);
        drop(repository);
        remove_test_workspace(root);
        assert_eq!(
            observed,
            (
                Err("multiple Git paths match 'Case.txt'".to_owned()),
                before,
                Some(false),
            )
        );
    }

    #[test]
    fn assign_git_identity_accepts_unborn_repository() {
        let (store, root) = test_store("assign-unborn-identity");
        let git_root = root.join("repo");
        let repository = Repository::init(&git_root).required("initialize unborn Git fixture");
        let store = store.with_repository(&git_root);
        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
            .required("open file");
        store
            .assign_file("src/main.rs", "target", "assigned")
            .required("assign unborn file");
        let assigned = store.read("read").required("read assigned file");
        let observed = assigned.changelists["target"].files[0].auto;
        drop(repository);
        remove_test_workspace(root);
        assert_eq!(observed, Some(false));
    }

    #[test]
    fn assign_files_rejects_empty_list_without_mutating_pending_state() {
        let (store, root) = test_store("assign-files-empty");
        store
            .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
            .required("open file");
        let before_bytes = fs::read(store.pending_path()).required("read pending before rejection");
        let before_state = store
            .read("ignored")
            .required("read state before rejection");
        let paths = Vec::new();

        let result = store.assign_files(&paths, "feature", "rejected");
        assert!(matches!(
            result,
            Err(WorkspaceStoreError::Workspace(
                WorkspaceOpError::AssignRequiresFiles
            ))
        ));
        assert_eq!(
            fs::read(store.pending_path()).required("read pending after rejection"),
            before_bytes
        );
        assert_eq!(
            store.read("ignored").required("read state after rejection"),
            before_state
        );
        remove_test_workspace(root);
    }

    #[test]
    fn rejected_mutation_keeps_existing_pending_bytes_unchanged() {
        let (store, root) = test_store("rejected");
        let state = default_pending_state("initial");
        sidecar::write_pending(&store.pending_path(), &state).required("write initial pending");
        let before = fs::read(store.pending_path()).required("read initial pending");

        let result = store.create_changelist("feature/fix", "invalid", "rejected");
        assert!(matches!(
            result,
            Err(WorkspaceStoreError::Workspace(
                WorkspaceOpError::Changelist(_)
            ))
        ));
        assert_eq!(
            fs::read(store.pending_path()).required("read unchanged pending"),
            before
        );
        remove_test_workspace(root);
    }

    #[test]
    fn malformed_pending_refuses_mutation_without_replacing_bytes() {
        let (store, root) = test_store("malformed");
        fs::create_dir_all(store.lock_path()).required("create worktree directory");
        fs::write(store.pending_path(), b"{ malformed pending").required("write malformed pending");
        let before = fs::read(store.pending_path()).required("read malformed pending");

        let result = store.create_changelist("feature", "should refuse", "rejected");
        assert!(matches!(
            result,
            Err(WorkspaceStoreError::Sidecar(SidecarError::Parse { .. }))
        ));
        assert_eq!(
            fs::read(store.pending_path()).required("read unchanged malformed pending"),
            before
        );
        remove_test_workspace(root);
    }

    #[test]
    fn rollback_removes_nested_created_directories_after_files() {
        let (_store, root) = test_store("rollback-directories");
        let outer = root.join("dir");
        let inner = outer.join("nested");
        let outer_file = outer.join("sibling.txt");
        let inner_file = inner.join("file.txt");
        fs::create_dir_all(&inner).required("create rollback directories");
        fs::write(&outer_file, b"sibling").required("write rollback sibling");
        fs::write(&inner_file, b"nested").required("write rollback nested");

        WorkspaceStore::restore_files_and_directories(
            &[(outer_file.clone(), None), (inner_file.clone(), None)],
            &[outer.clone(), inner.clone()],
        )
        .required("restore rollback directories");

        assert!(!outer_file.exists());
        assert!(!inner_file.exists());
        assert!(!outer.exists());
        assert!(!inner.exists());
        remove_test_workspace(root);
    }

    #[test]
    fn submitted_revert_rolls_back_all_state_when_pending_write_fails() {
        let (store, root) = test_store("submitted-rollback");
        let repo_root = root.join("repo");
        fs::create_dir_all(&repo_root).required("create submitted test repository");
        let repository = Repository::init(&repo_root).required("initialize submitted repository");

        commit_index(&repository, "initial");
        let worktree = repository
            .workdir()
            .required("submitted repository has a worktree");
        let sibling = Path::new("dir/sibling.txt");
        let nested = Path::new("dir/nested/file.txt");
        fs::create_dir_all(worktree.join("dir/nested")).required("create submitted files");
        fs::write(worktree.join(sibling), b"sibling\n").required("write submitted sibling");
        fs::write(worktree.join(nested), b"nested\n").required("write submitted nested");
        {
            let mut index = repository.index().required("read submitted add index");
            index.add_path(sibling).required("stage submitted sibling");
            index.add_path(nested).required("stage submitted nested");
            index.write().required("write submitted add index");
        }
        commit_index(&repository, "add files");
        fs::remove_file(worktree.join(sibling)).required("remove submitted sibling");
        fs::remove_file(worktree.join(nested)).required("remove submitted nested");
        fs::remove_dir(worktree.join("dir/nested")).required("remove submitted nested directory");
        fs::remove_dir(worktree.join("dir")).required("remove submitted directory");
        {
            let mut index = repository.index().required("read submitted delete index");
            index
                .remove_path(sibling)
                .required("stage submitted sibling delete");
            index
                .remove_path(nested)
                .required("stage submitted nested delete");
            index.write().required("write submitted delete index");
        }
        let target = commit_index(&repository, "delete files");
        let discovered =
            GitRepository::discover(&repo_root).required("discover submitted repository");
        let pending_before = store.pending_path();
        let counter_before = store.counter_path();
        sidecar::write_pending(&pending_before, &default_pending_state("before rollback"))
            .required("write submitted pending state");
        fs::write(&counter_before, b"41\n").required("write submitted counter");
        let pending_bytes_before = fs::read(&pending_before).required("read submitted pending");
        let counter_bytes_before = fs::read(&counter_before).required("read submitted counter");
        let result = store.revert_submitted_change_with_pending_writer(
            SubmittedRevertRequest {
                repo_root: &repo_root,
                repository: &discovered,
                clone_prefix: "main",
                target,
                force: false,
                timestamp: "rollback",
            },
            |path, _state| {
                fs::write(path, b"{corrupted pending state}")
                    .required("corrupt pending state before failure");
                Err(SidecarError::Write {
                    path: path.to_path_buf(),
                    source: Box::new(io::Error::other("injected pending write failure")),
                })
            },
        );

        assert!(matches!(result, Err(WorkspaceStoreError::Sidecar(_))));
        assert!(!worktree.join(sibling).exists());
        assert!(!worktree.join(nested).exists());
        assert!(!worktree.join("dir").exists());
        assert_eq!(
            fs::read(&pending_before).required("read rolled back pending"),
            pending_bytes_before
        );
        assert_eq!(
            fs::read(&counter_before).required("read rolled back counter"),
            counter_bytes_before
        );
        remove_test_workspace(root);
    }

    #[test]
    fn revert_named_cl_with_stale_chunk_assignment_refuses_instead_of_deleting_unassigned_edits() {
        let (store, root) = test_store("revert-stale-chunk");
        let repo_root = root.join("repo");
        fs::create_dir_all(&repo_root).required("create stale-chunk repo");
        let repository = Repository::init(&repo_root).required("init stale-chunk repo");
        let file = repo_root.join("shared.txt");
        let head_bytes = b"one\ntwo\nthree\nfour\nfive\n";
        fs::write(&file, head_bytes).required("write stale-chunk head file");
        let mut index = repository.index().required("read stale-chunk index");
        index
            .add_path(Path::new("shared.txt"))
            .required("stage stale-chunk file");
        index.write().required("persist stale-chunk index");
        let head_oid = commit_index(&repository, "initial");
        let discovered =
            GitRepository::discover(&repo_root).required("discover stale-chunk repository");

        // Worktree has two edits: line 1 was edited again after being assigned to `cl-a`
        // (making `cl-a`'s chunk assignment stale), and line 5 is an unassigned `default` edit.
        let working_bytes = b"one-mutated\ntwo\nthree\nfour\nfive-default\n";
        fs::write(&file, working_bytes).required("write mutated shared file");

        let mut pending = default_pending_state("stale-chunk-seed");
        pending.changelists.insert(
            "cl-a".to_owned(),
            crate::sidecar::PendingChangelist {
                description: "stale chunk cl".to_owned(),
                files: vec![OpenedFile {
                    workspace_path: "shared.txt".to_owned(),
                    depot_path: "//depot/shared.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: head_oid.to_string(),
                    opened_at: "stale-chunk-seed".to_owned(),
                    auto: None,
                    moved_from: None,
                }],
                created_at: "stale-chunk-seed".to_owned(),
                updated_at: "stale-chunk-seed".to_owned(),
                blocks: None,
            },
        );
        pending.chunk_ownership = Some(std::collections::BTreeMap::from([(
            "//depot/shared.txt".to_owned(),
            vec![ChunkAssignment {
                head_start: 10,
                head_lines: 1,
                cl: "cl-a".to_owned(),
                sig: Some("stale-signature-that-matches-nothing".to_owned()),
            }],
        )]));
        sidecar::write_pending(&store.pending_path(), &pending)
            .required("write stale-chunk pending state");
        drop(discovered);

        let result =
            store.revert_opened_files(&repo_root, &[], Some("cl-a"), true, "stale-chunk-revert");

        let error = result.required_err(
            "reverting a changelist whose chunk ownership cannot be resolved must refuse instead of discarding unassigned edits",
        );
        let message = error.to_string();
        assert!(
            message.contains("unresolved") || message.contains("chunk ownership"),
            "expected unresolved chunk ownership error, got: {message}"
        );
        assert_eq!(
            fs::read(&file).required("read shared.txt after refused revert"),
            working_bytes
        );
        remove_test_workspace(root);
    }

    #[test]
    fn reconcile_retries_cleanly_after_mid_refresh_state_write_failure() {
        let (store, root) = test_store("reconcile-retry");
        let repo_root = root.join("repo");
        fs::create_dir_all(&repo_root).required("create repo root");
        let raw = Repository::init(&repo_root).required("init repo");
        raw.config()
            .required("open config")
            .set_bool("core.autocrlf", false)
            .required("disable autocrlf");
        let sig =
            Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("signature");
        fs::write(repo_root.join("tracked.txt"), b"from-bytes\n").required("write from");
        let mut idx = raw.index().required("open index");
        idx.add_path(Path::new("tracked.txt"))
            .required("stage from");
        idx.write().required("write index");
        let t1 = raw
            .find_tree(idx.write_tree().required("tree 1"))
            .required("find t1");
        let from = raw
            .commit(Some("refs/heads/main"), &sig, &sig, "from", &t1, &[])
            .required("commit from");
        raw.set_head("refs/heads/main").required("set head");

        let b2 = raw.blob(b"to-bytes\n").required("blob to");
        let mut tb = raw.treebuilder(Some(&t1)).required("treebuilder");
        tb.insert("tracked.txt", b2, 0o100644).required("insert to");
        let t2 = raw
            .find_tree(tb.write().required("tree 2"))
            .required("find t2");
        let parent = raw.find_commit(from).required("find from");
        let to = raw
            .commit(Some("refs/heads/main"), &sig, &sig, "to", &t2, &[&parent])
            .required("commit to");
        drop(parent);
        drop(t2);
        drop(tb);
        drop(t1);
        drop(idx);
        drop(raw);

        // Seed state.json with stale_checkout = from -> to while worktree is still at `from`.
        let seeded_state = WorkspaceState {
            version: STATE_VERSION,
            last_known_head: Some(from.to_string()),
            last_reconcile_at: Some("seed".to_owned()),
            stale_checkout: Some(crate::sidecar::StaleCheckout {
                from: from.to_string(),
                to: to.to_string(),
            }),
        };
        let state_path = store.paths.state_path(&store.worktree);
        sidecar::write_state(&state_path, &seeded_state).required("write seeded state");

        let discovered = GitRepository::discover(&repo_root).required("discover repo");
        let err = store
            .reconcile_with_writers(
                &discovered,
                "first-try",
                default_pending_state("first-try"),
                WorkspaceState {
                    version: STATE_VERSION,
                    last_known_head: None,
                    last_reconcile_at: None,
                    stale_checkout: None,
                },
                sidecar::write_pending,
                |path, _| {
                    Err(SidecarError::Write {
                        path: path.to_path_buf(),
                        source: Box::new(std::io::Error::other("injected state write failure")),
                    })
                },
            )
            .required_err("first reconcile must fail on injected state write error");
        assert!(err.to_string().contains("injected state write failure"));
        // Worktree already moved to `to`, while state.json still holds stale_checkout.
        assert_eq!(
            fs::read(repo_root.join("tracked.txt")).required("read refreshed worktree"),
            b"to-bytes\n"
        );
        let (persisted, _) = sidecar::read_state_strict(&state_path, seeded_state.clone())
            .required("read persisted state");
        assert!(persisted.stale_checkout.is_some());

        // Retry must converge cleanly instead of wedging with StaleCheckout.
        let report = store
            .reconcile(&discovered, "retry")
            .required("retry reconcile must converge cleanly");
        assert!(report.stale_checkout_refreshed);
        let (converged, _) =
            sidecar::read_state_strict(&state_path, seeded_state).required("read converged state");
        assert!(converged.stale_checkout.is_none());
        assert_eq!(converged.last_known_head, Some(to.to_string()));
        drop(discovered);
        remove_test_workspace(root);
    }

    #[test]
    fn move_revert_destination_distinction_respects_repository_case_sensitivity() {
        assert!(
            move_revert_destination_is_distinct("foo.txt", "Foo.txt", false),
            "case-sensitive repos must treat Foo.txt and foo.txt as distinct files"
        );
        assert!(
            !move_revert_destination_is_distinct("foo.txt", "Foo.txt", true),
            "case-insensitive repos treat Foo.txt and foo.txt as the same physical slot"
        );
        assert!(
            !move_revert_destination_is_distinct("caf\u{00e9}.txt", "Caf\u{00e9}.txt", true),
            "case-insensitive repos must fold non-ASCII case-only renames to one slot"
        );
        assert!(
            move_revert_destination_is_distinct("caf\u{00e9}.txt", "Caf\u{00e9}.txt", false),
            "case-sensitive repos must keep non-ASCII case variants distinct"
        );
        assert!(
            !move_revert_destination_is_distinct("same.txt", "same.txt", false),
            "identical paths are never distinct"
        );
    }

    #[test]
    fn paths_are_derived_from_workspace_paths() {
        let (store, root) = test_store("paths");
        let worktree = root.join("worktrees").join("main");
        assert_eq!(store.pending_path(), worktree.join("pending.json"));
        assert_eq!(store.lock_path(), worktree);
        remove_test_workspace(root);
    }

    #[allow(dead_code)]
    fn _chunk_assignment_shape_is_wire_compatible() {
        let assignment = ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: "feature".to_owned(),
            sig: None,
        };
        assert_eq!(assignment.cl, "feature");
    }
}
