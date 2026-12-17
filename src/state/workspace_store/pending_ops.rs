use super::*;

#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static TEST_PENDING_WRITE_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_test_pending_write_count() {
    TEST_PENDING_WRITE_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn test_pending_write_count() -> usize {
    TEST_PENDING_WRITE_COUNT.with(Cell::get)
}

#[cfg(test)]
fn record_test_pending_write() {
    TEST_PENDING_WRITE_COUNT.with(|count| count.set(count.get().saturating_add(1)));
}

struct ReconcileInputs<FP, FS> {
    pending_fallback: PendingState,
    state_fallback: WorkspaceState,
    write_pending: FP,
    write_state: FS,
    observe_worktree: bool,
}

impl WorkspaceStore {
    pub fn write_pending_to_path(path: &Path, state: &PendingState) -> Result<(), SidecarError> {
        let result = sidecar::write_pending(path, state);
        #[cfg(test)]
        record_test_pending_write();
        result
    }

    pub fn write_pending_state(&self, state: &PendingState) -> Result<(), SidecarError> {
        Self::write_pending_to_path(&self.pending_path(), state)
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
                let write_result = sidecar::write_pending(&pending_path, &state);
                #[cfg(test)]
                record_test_pending_write();
                write_result.map_err(MutationError::Sidecar)?;
                Ok(result)
            },
        ))
    }

    pub(super) fn mutate<T, F>(
        &self,
        timestamp: &str,
        operation: F,
    ) -> Result<T, WorkspaceStoreError>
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
                let write_result = sidecar::write_pending(&pending_path, &state);
                #[cfg(test)]
                record_test_pending_write();
                write_result.map_err(MutationError::Sidecar)?;
                Ok(result)
            },
        ))
    }

    pub(super) fn mutate_workspace_repair<T, F>(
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
                    let write_result = sidecar::write_pending(&pending_path, &state);
                    #[cfg(test)]
                    record_test_pending_write();
                    write_result.map_err(MutationError::Sidecar)?;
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

    pub(crate) fn reconcile_state_only(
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

        self.reconcile_with_writers_inner(
            repository,
            timestamp,
            ReconcileInputs {
                pending_fallback,
                state_fallback,
                write_pending: sidecar::write_pending,
                write_state: sidecar::write_state,
                observe_worktree: false,
            },
        )
    }

    pub(super) fn reconcile_with_writers<FP, FS>(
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
        self.reconcile_with_writers_inner(
            repository,
            timestamp,
            ReconcileInputs {
                pending_fallback,
                state_fallback,
                write_pending,
                write_state,
                observe_worktree: true,
            },
        )
    }

    fn reconcile_with_writers_inner<FP, FS>(
        &self,
        repository: &crate::git_engine::GitRepository,
        timestamp: &str,
        inputs: ReconcileInputs<FP, FS>,
    ) -> Result<crate::reconcile::ReconcileReport, WorkspaceStoreError>
    where
        FP: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
        FS: FnOnce(&Path, &WorkspaceState) -> Result<(), SidecarError>,
    {
        let ReconcileInputs {
            pending_fallback,
            state_fallback,
            write_pending,
            write_state,
            observe_worktree,
        } = inputs;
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
                let report = if observe_worktree {
                    crate::reconcile::reconcile(
                        repository,
                        &mut next_pending,
                        &mut next_state,
                        timestamp,
                    )
                } else {
                    crate::reconcile::reconcile_state_only(
                        repository,
                        &mut next_pending,
                        &mut next_state,
                        timestamp,
                    )
                }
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
}

#[cfg(test)]
mod pending_write_count_tests {
    #[test]
    fn pending_write_count_helpers_are_callable() {
        super::super::reset_test_pending_write_count();
        assert_eq!(super::super::test_pending_write_count(), 0);
    }
}
