use super::*;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RedoRetentionJournalPhase {
    Prepared,
    HistoryApplied,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RedoRetentionJournal {
    pub version: u32,
    #[serde(rename = "historyPath")]
    pub history_path: String,
    pub phase: RedoRetentionJournalPhase,
    #[serde(rename = "historyBefore")]
    pub history_before: UndoHistory,
    #[serde(rename = "historyAfter")]
    pub history_after: UndoHistory,
    #[serde(rename = "cleanupRoots")]
    pub cleanup_roots: Vec<PathBuf>,
}

pub fn redo_retention_journal_path(history_path: impl AsRef<Path>) -> PathBuf {
    history_path
        .as_ref()
        .with_file_name("redo-retention-transaction.json")
}

pub fn read_redo_retention_journal(
    path: impl AsRef<Path>,
) -> Result<RedoRetentionJournal, UndoError> {
    let path = path.as_ref();
    let (journal, existed) = sidecar::read_json_strict(path, empty_redo_retention_journal())?;
    if !existed {
        return Err(UndoError::MissingRedoRetentionJournal {
            path: path.to_path_buf(),
        });
    }
    validate_redo_retention_journal(path, &journal)?;
    Ok(journal)
}

pub fn write_redo_retention_journal(
    path: impl AsRef<Path>,
    journal: &RedoRetentionJournal,
) -> Result<(), UndoError> {
    let path = path.as_ref();
    validate_redo_retention_journal(path, journal)?;
    sidecar::write_json_atomic(path, journal)?;
    Ok(())
}

pub fn recover_redo_retaining_stashes(
    history_path: impl AsRef<Path>,
) -> Result<Vec<PathBuf>, UndoError> {
    let history_path = history_path.as_ref().to_path_buf();
    let journal_path = redo_retention_journal_path(&history_path);
    let journal = read_redo_retention_journal(&journal_path)?;
    let history = read_history(&history_path)?;

    if history == journal.history_after {
        remove_redo_retention_journal(&journal_path)?;
        return Ok(journal.cleanup_roots);
    }

    if history != journal.history_before {
        return Err(UndoError::RedoRetentionRecoveryConflict {
            path: history_path,
            reason: "history changed outside the recorded redo retention transaction",
        });
    }

    write_history(&history_path, &journal.history_after)?;
    remove_redo_retention_journal(&journal_path)?;
    Ok(journal.cleanup_roots)
}

pub fn recover_redo_retaining_stashes_with_lock(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
) -> Result<(), RedoRetentionTransactionError> {
    let mut lock = LockGuard::acquire(lock_dir).map_err(RedoRetentionTransactionError::Acquire)?;
    let operation_result = (|| {
        let history_path = history_path.as_ref();
        if let Some(journal) = load_and_apply_redo_retention_journal_if_present(history_path)? {
            drain_cleanup_roots_with_journal(history_path, snapshot_root.as_ref(), journal)?;
        }
        Ok(())
    })();
    let release_result = lock.release();
    match (operation_result, release_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(operation), Ok(())) => Err(RedoRetentionTransactionError::Operation(Box::new(
            operation,
        ))),
        (Ok(()), Err(release)) => Err(RedoRetentionTransactionError::Release(release)),
        (Err(operation), Err(release)) => Err(RedoRetentionTransactionError::OperationAndRelease {
            operation: Box::new(operation),
            release,
        }),
    }
}

#[derive(Debug)]
pub enum RedoRetentionTransactionError {
    Acquire(LockError),
    Operation(Box<UndoError>),
    Release(LockReleaseError),
    OperationAndRelease {
        operation: Box<UndoError>,
        release: LockReleaseError,
    },
}

impl fmt::Display for RedoRetentionTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Acquire(error) => error.fmt(formatter),
            Self::Operation(error) => error.fmt(formatter),
            Self::Release(error) => error.fmt(formatter),
            Self::OperationAndRelease { operation, release } => write!(
                formatter,
                "redo retention operation failed: {operation}; lock release failed: {release}"
            ),
        }
    }
}

impl std::error::Error for RedoRetentionTransactionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Acquire(error) => Some(error),
            Self::Operation(error) => Some(error),
            Self::Release(error) => Some(error),
            Self::OperationAndRelease { operation, .. } => Some(operation),
        }
    }
}

#[derive(Debug)]
pub enum MutationHistoryTransactionError {
    Acquire(LockError),
    Operation(Box<UndoError>),
    Release(LockReleaseError),
    OperationAndRelease {
        operation: Box<UndoError>,
        release: LockReleaseError,
    },
}

impl fmt::Display for MutationHistoryTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Acquire(error) => error.fmt(formatter),
            Self::Operation(error) => error.fmt(formatter),
            Self::Release(error) => error.fmt(formatter),
            Self::OperationAndRelease { operation, release } => write!(
                formatter,
                "mutation history operation failed: {operation}; lock release failed: {release}"
            ),
        }
    }
}

impl std::error::Error for MutationHistoryTransactionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Acquire(error) => Some(error),
            Self::Operation(error) => Some(error),
            Self::Release(error) => Some(error),
            Self::OperationAndRelease { operation, .. } => Some(operation),
        }
    }
}

pub(super) fn persist_successful_mutation_at_path(
    history_path: &Path,
    snapshot_root: &Path,
    operation: UndoOperation,
    discarded_at: &str,
    redo_max_entries: usize,
    retention: Option<UndoRetention>,
    mut cleanup_roots: Vec<PathBuf>,
) -> Result<RedoRetentionJournal, UndoError> {
    let history_before = read_history(history_path)?;
    let mut history = history_before.clone();
    let mut current_cleanup_roots =
        discard_redo_retaining_stashes(&mut history, discarded_at, redo_max_entries)?;
    let mut cleanup_paths = cleanup_roots.iter().cloned().collect();
    for cleanup_root in current_cleanup_roots.drain(..) {
        add_cleanup_root(&mut cleanup_roots, &mut cleanup_paths, cleanup_root);
    }
    history.undo.push(operation);
    if let Some(retention) = retention {
        let evicted = evict_undo_history(&mut history, retention)?;
        collect_evicted_cleanup_roots(evicted, &mut cleanup_roots);
    }

    let cleanup_roots = rebase_cleanup_roots(snapshot_root, cleanup_roots)?;
    validate_cleanup_roots(snapshot_root, &cleanup_roots)?;

    let journal_path = redo_retention_journal_path(history_path);
    write_redo_retention_journal(
        &journal_path,
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::Prepared,
            history_before: history_before.clone(),
            history_after: history.clone(),
            cleanup_roots: cleanup_roots.clone(),
        },
    )?;
    write_history(history_path, &history)?;
    let applied = RedoRetentionJournal {
        version: REDO_RETENTION_JOURNAL_VERSION,
        history_path: history_path.to_string_lossy().into_owned(),
        phase: RedoRetentionJournalPhase::HistoryApplied,
        history_before,
        history_after: history,
        cleanup_roots,
    };
    write_redo_retention_journal(&journal_path, &applied)?;
    Ok(applied)
}

pub fn record_successful_mutation_with_lock(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
    operation: UndoOperation,
    discarded_at: &str,
    max_entries: usize,
) -> Result<(), MutationHistoryTransactionError> {
    record_successful_mutation_with_policy(
        history_path,
        lock_dir,
        snapshot_root,
        operation,
        discarded_at,
        max_entries,
        None,
    )
}

pub fn record_successful_mutation_with_retention(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
    operation: UndoOperation,
    discarded_at: &str,
    retention: UndoRetention,
) -> Result<(), MutationHistoryTransactionError> {
    record_successful_mutation_with_policy(
        history_path,
        lock_dir,
        snapshot_root,
        operation,
        discarded_at,
        retention.max_entries,
        Some(retention),
    )
}

pub(super) fn record_successful_mutation_with_policy(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
    operation: UndoOperation,
    discarded_at: &str,
    redo_max_entries: usize,
    retention: Option<UndoRetention>,
) -> Result<(), MutationHistoryTransactionError> {
    let snapshot_root = snapshot_root.as_ref();
    let mut lock =
        LockGuard::acquire(lock_dir).map_err(MutationHistoryTransactionError::Acquire)?;
    let operation_result = (|| {
        let history_path = history_path.as_ref();
        let cleanup_roots = load_and_apply_redo_retention_journal_if_present(history_path)?
            .map(|journal| journal.cleanup_roots)
            .unwrap_or_default();
        let mut phases = crate::perf::Steps::start("undo:record");
        let applied = persist_successful_mutation_at_path(
            history_path,
            snapshot_root,
            operation,
            discarded_at,
            redo_max_entries,
            retention,
            cleanup_roots,
        )?;
        phases.next("undo:prune");
        drain_cleanup_roots_with_journal(history_path, snapshot_root, applied)?;
        Ok(())
    })();
    let release_result = lock.release();
    match (operation_result, release_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(operation), Ok(())) => Err(MutationHistoryTransactionError::Operation(Box::new(
            operation,
        ))),
        (Ok(()), Err(release)) => Err(MutationHistoryTransactionError::Release(release)),
        (Err(operation), Err(release)) => {
            Err(MutationHistoryTransactionError::OperationAndRelease {
                operation: Box::new(operation),
                release,
            })
        }
    }
}

pub fn discard_redo_retaining_stashes(
    history: &mut UndoHistory,
    discarded_at: &str,
    max_entries: usize,
) -> Result<Vec<PathBuf>, UndoError> {
    let existing_stashes = history.stashes.clone().unwrap_or_default();
    let mut retained = existing_stashes.clone();
    let mut seen_event_ids = HashSet::new();
    let mut seen_stash_paths = HashSet::new();

    for entry in &existing_stashes {
        register_stash_identity(&mut seen_event_ids, &mut seen_stash_paths, entry)?;
    }
    for operation in &history.redo {
        if let Some(stash) = &operation.stash {
            let entry = UndoStashEntry {
                event_id: operation.event_id.clone(),
                command: operation.command.clone(),
                recorded_at: operation.recorded_at.clone(),
                discarded_at: discarded_at.to_owned(),
                stash: stash.clone(),
            };
            register_stash_identity(&mut seen_event_ids, &mut seen_stash_paths, &entry)?;
            retained.push(entry);
        }
    }

    let mut cleanup_roots = Vec::new();
    let mut cleanup_paths = HashSet::new();
    for operation in &history.redo {
        if operation.stash.is_none() {
            add_cleanup_root(
                &mut cleanup_roots,
                &mut cleanup_paths,
                PathBuf::from(&operation.before.file),
            );
            add_cleanup_root(
                &mut cleanup_roots,
                &mut cleanup_paths,
                PathBuf::from(&operation.after.file),
            );
        }
    }

    let evicted_count = retained.len().saturating_sub(max_entries);
    for entry in retained.drain(..evicted_count) {
        add_cleanup_root(
            &mut cleanup_roots,
            &mut cleanup_paths,
            PathBuf::from(&entry.stash.file),
        );
    }

    history.redo.clear();
    history.stashes = if retained.is_empty() {
        None
    } else {
        Some(retained)
    };
    Ok(cleanup_roots)
}

pub fn evict_undo_history(
    history: &mut UndoHistory,
    retention: UndoRetention,
) -> Result<Vec<UndoOperation>, UndoError> {
    let _sample = crate::perf::sample("undo:measure-snapshots");
    let count_keep_from = history.undo.len().saturating_sub(retention.max_entries);
    let floor_keep_from = history.undo.len().saturating_sub(retention.min_entries);
    let mut byte_keep_from = 0;
    let mut bytes: u64 = 0;

    for index in (0..history.undo.len()).rev() {
        let remaining_bytes = retention.max_bytes.saturating_sub(bytes);
        let measured = measure_operation_snapshot_bytes(&history.undo[index], remaining_bytes)?;
        if measured.exceeded {
            byte_keep_from = (index + 1).max(floor_keep_from);
            break;
        }
        bytes = bytes.saturating_add(measured.bytes);
    }

    let evict_count = count_keep_from
        .max(byte_keep_from)
        .min(history.undo.len().saturating_sub(retention.min_entries));
    Ok(history.undo.drain(..evict_count).collect())
}

fn collect_evicted_cleanup_roots(evicted: Vec<UndoOperation>, cleanup_roots: &mut Vec<PathBuf>) {
    let mut cleanup_paths = cleanup_roots.iter().cloned().collect();
    for operation in evicted {
        for snapshot in [&operation.before, &operation.after] {
            add_cleanup_root(
                cleanup_roots,
                &mut cleanup_paths,
                PathBuf::from(&snapshot.file),
            );
        }
        if let Some(snapshot_root) = Path::new(&operation.before.file).parent() {
            add_cleanup_root(
                cleanup_roots,
                &mut cleanup_paths,
                snapshot_root.join(format!("{}-current", operation.event_id)),
            );
        }
        if let Some(stash) = operation.stash {
            add_cleanup_root(cleanup_roots, &mut cleanup_paths, PathBuf::from(stash.file));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndoRetentionScan {
    pub total_entries: usize,
    pub evictable_entries: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndoRetentionPrune {
    pub evicted_entries: usize,
    pub reclaimed_bytes: u64,
}

pub fn inspect_undo_retention(
    workspace_root: impl AsRef<Path>,
    retention: UndoRetention,
) -> Result<UndoRetentionScan, UndoError> {
    let history_path = undo_history_path(workspace_root.as_ref());
    let mut history = read_history(&history_path)?;
    let total_entries = history.undo.len();
    let evicted = evict_undo_history(&mut history, retention)?;
    Ok(UndoRetentionScan {
        total_entries,
        evictable_entries: evicted.len(),
    })
}

pub fn enforce_undo_retention(
    workspace_root: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    retention: UndoRetention,
) -> Result<UndoRetentionPrune, UndoHygieneTransactionError> {
    let workspace_root = workspace_root.as_ref();
    let mut lock = LockGuard::acquire(lock_dir).map_err(UndoHygieneTransactionError::Acquire)?;
    let operation_result = (|| {
        let history_path = undo_history_path(workspace_root);
        let snapshot_dir = snapshot_root(workspace_root);
        let mut cleanup_roots = load_and_apply_redo_retention_journal_if_present(&history_path)?
            .map(|journal| journal.cleanup_roots)
            .unwrap_or_default();
        let history_before = read_history(&history_path)?;
        let mut history = history_before.clone();
        let evicted = evict_undo_history(&mut history, retention)?;
        let evicted_entries = evicted.len();
        if evicted_entries == 0 && cleanup_roots.is_empty() {
            return Ok(UndoRetentionPrune {
                evicted_entries: 0,
                reclaimed_bytes: 0,
            });
        }
        collect_evicted_cleanup_roots(evicted, &mut cleanup_roots);
        let cleanup_roots = rebase_cleanup_roots(&snapshot_dir, cleanup_roots)?;
        validate_cleanup_roots(&snapshot_dir, &cleanup_roots)?;
        let mut reclaimed_bytes: u64 = 0;
        for root in &cleanup_roots {
            if let Ok(measured) = measure_snapshot_tree(root, u64::MAX) {
                reclaimed_bytes = reclaimed_bytes.saturating_add(measured.bytes);
            }
        }

        let journal_path = redo_retention_journal_path(&history_path);
        write_redo_retention_journal(
            &journal_path,
            &RedoRetentionJournal {
                version: REDO_RETENTION_JOURNAL_VERSION,
                history_path: history_path.to_string_lossy().into_owned(),
                phase: RedoRetentionJournalPhase::Prepared,
                history_before: history_before.clone(),
                history_after: history.clone(),
                cleanup_roots: cleanup_roots.clone(),
            },
        )?;
        write_history(&history_path, &history)?;
        let applied = RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::HistoryApplied,
            history_before,
            history_after: history,
            cleanup_roots,
        };
        write_redo_retention_journal(&journal_path, &applied)?;
        drain_cleanup_roots_with_journal(&history_path, &snapshot_dir, applied)?;
        Ok(UndoRetentionPrune {
            evicted_entries,
            reclaimed_bytes,
        })
    })();
    let release_result = lock.release();
    match (operation_result, release_result) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(operation), Ok(())) => {
            Err(UndoHygieneTransactionError::Operation(Box::new(operation)))
        }
        (Ok(_), Err(release)) => Err(UndoHygieneTransactionError::Release(release)),
        (Err(operation), Err(release)) => Err(UndoHygieneTransactionError::OperationAndRelease {
            operation: Box::new(operation),
            release,
        }),
    }
}

pub(super) struct MeasuredSnapshotBytes {
    pub(super) bytes: u64,
    pub(super) exceeded: bool,
}

pub(super) fn measure_operation_snapshot_bytes(
    operation: &UndoOperation,
    remaining_bytes: u64,
) -> Result<MeasuredSnapshotBytes, UndoError> {
    let mut bytes = 0;
    for snapshot in [&operation.before, &operation.after] {
        let measured = measure_snapshot_tree(
            Path::new(&snapshot.file),
            remaining_bytes.saturating_sub(bytes),
        )?;
        bytes = bytes.saturating_add(measured.bytes);
        if measured.exceeded {
            return Ok(MeasuredSnapshotBytes {
                bytes,
                exceeded: true,
            });
        }
    }
    if let Some(snapshot_root) = Path::new(&operation.before.file).parent() {
        let current = snapshot_root.join(format!("{}-current", operation.event_id));
        let measured = measure_snapshot_tree(&current, remaining_bytes.saturating_sub(bytes))?;
        bytes = bytes.saturating_add(measured.bytes);
        if measured.exceeded {
            return Ok(MeasuredSnapshotBytes {
                bytes,
                exceeded: true,
            });
        }
    }
    Ok(MeasuredSnapshotBytes {
        bytes,
        exceeded: false,
    })
}

pub(super) fn measure_snapshot_tree(
    path: &Path,
    remaining_bytes: u64,
) -> Result<MeasuredSnapshotBytes, UndoError> {
    if !path.exists() {
        return Ok(MeasuredSnapshotBytes {
            bytes: 0,
            exceeded: false,
        });
    }
    if path.is_dir() {
        if let Some(bytes) = manifest::read_persisted_snapshot_bytes(path) {
            return Ok(MeasuredSnapshotBytes {
                bytes,
                exceeded: bytes > remaining_bytes,
            });
        }
    }
    let mut pending = vec![path.to_path_buf()];
    let mut bytes: u64 = 0;
    while let Some(current) = pending.pop() {
        let metadata = fs::metadata(&current).map_err(|source| UndoError::JournalIo {
            path: current.clone(),
            operation: "measure undo snapshot",
            source,
        })?;
        if metadata.is_file() {
            bytes = bytes.saturating_add(metadata.len());
            if bytes > remaining_bytes {
                return Ok(MeasuredSnapshotBytes {
                    bytes,
                    exceeded: true,
                });
            }
            continue;
        }
        for entry in fs::read_dir(&current).map_err(|source| UndoError::JournalIo {
            path: current.clone(),
            operation: "measure undo snapshot",
            source,
        })? {
            let entry = entry.map_err(|source| UndoError::JournalIo {
                path: current.clone(),
                operation: "measure undo snapshot",
                source,
            })?;
            pending.push(entry.path());
        }
    }
    Ok(MeasuredSnapshotBytes {
        bytes,
        exceeded: false,
    })
}

pub(super) fn load_and_apply_redo_retention_journal_if_present(
    history_path: &Path,
) -> Result<Option<RedoRetentionJournal>, UndoError> {
    let journal_path = redo_retention_journal_path(history_path);
    let journal = match read_redo_retention_journal(&journal_path) {
        Ok(journal) => journal,
        Err(UndoError::MissingRedoRetentionJournal { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let history = read_history(history_path)?;
    if history != journal.history_after {
        if history != journal.history_before {
            return Err(UndoError::RedoRetentionRecoveryConflict {
                path: history_path.to_path_buf(),
                reason: "history changed outside the recorded redo retention transaction",
            });
        }
        write_history(history_path, &journal.history_after)?;
    }
    let applied = RedoRetentionJournal {
        phase: RedoRetentionJournalPhase::HistoryApplied,
        ..journal
    };
    write_redo_retention_journal(&journal_path, &applied)?;
    Ok(Some(applied))
}

pub(super) fn drain_cleanup_roots_with_journal(
    history_path: &Path,
    snapshot_root: &Path,
    mut journal: RedoRetentionJournal,
) -> Result<(), UndoError> {
    let _sample = crate::perf::sample("undo:remove-snapshots");
    let journal_path = redo_retention_journal_path(history_path);
    let rebased = rebase_cleanup_roots(snapshot_root, std::mem::take(&mut journal.cleanup_roots))?;
    let validated = validate_cleanup_roots(snapshot_root, &rebased)?;
    let mut remaining = Vec::new();
    let mut removed = Vec::new();
    let mut first_error: Option<UndoError> = None;

    for cleanup_root in validated {
        let remove_result = match fs::symlink_metadata(&cleanup_root) {
            Ok(metadata) if metadata.is_dir() => match fs::remove_dir_all(&cleanup_root) {
                Ok(()) => Ok(()),
                Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(source) => Err(UndoError::SnapshotCleanupIo {
                    path: cleanup_root.clone(),
                    operation: "remove",
                    source,
                }),
            },
            Ok(metadata) if metadata.is_file() && image::is_recovery_image(&cleanup_root) => {
                fs::remove_file(&cleanup_root).map_err(|source| UndoError::SnapshotCleanupIo {
                    path: cleanup_root.clone(),
                    operation: "remove",
                    source,
                })
            }
            Ok(_) => Err(not_a_snapshot(&cleanup_root)),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(UndoError::SnapshotCleanupIo {
                path: cleanup_root.clone(),
                operation: "remove",
                source,
            }),
        };
        if let Err(error) = remove_result {
            if first_error.is_none() {
                first_error = Some(error);
            }
            remaining.push(cleanup_root);
        } else {
            removed.push(cleanup_root);
        }
    }
    if let Err(error) = unpin_images(snapshot_root, &removed) {
        remaining.append(&mut removed);
        first_error.get_or_insert(error);
    }

    if let Some(error) = first_error {
        journal.phase = RedoRetentionJournalPhase::HistoryApplied;
        journal.cleanup_roots = remaining;
        write_redo_retention_journal(&journal_path, &journal)?;
        return Err(error);
    }

    remove_redo_retention_journal(&journal_path)?;
    Ok(())
}

pub(super) fn recover_redo_retention_if_present(
    history_path: &Path,
) -> Result<Vec<PathBuf>, UndoError> {
    match recover_redo_retaining_stashes(history_path) {
        Ok(cleanup_roots) => Ok(cleanup_roots),
        Err(UndoError::MissingRedoRetentionJournal { .. }) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub(super) fn persist_redo_retaining_stashes_journal_at_path(
    history_path: &Path,
    snapshot_root: &Path,
    discarded_at: &str,
    max_entries: usize,
    mut cleanup_roots: Vec<PathBuf>,
) -> Result<RedoRetentionJournal, UndoError> {
    let history_before = read_history(history_path)?;
    let mut history = history_before.clone();
    let mut current_cleanup_roots =
        discard_redo_retaining_stashes(&mut history, discarded_at, max_entries)?;
    let mut cleanup_paths = cleanup_roots.iter().cloned().collect();
    for cleanup_root in current_cleanup_roots.drain(..) {
        add_cleanup_root(&mut cleanup_roots, &mut cleanup_paths, cleanup_root);
    }
    let cleanup_roots = rebase_cleanup_roots(snapshot_root, cleanup_roots)?;
    validate_cleanup_roots(snapshot_root, &cleanup_roots)?;
    let journal_path = redo_retention_journal_path(history_path);
    write_redo_retention_journal(
        &journal_path,
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::Prepared,
            history_before: history_before.clone(),
            history_after: history.clone(),
            cleanup_roots: cleanup_roots.clone(),
        },
    )?;
    write_history(history_path, &history)?;
    let applied = RedoRetentionJournal {
        version: REDO_RETENTION_JOURNAL_VERSION,
        history_path: history_path.to_string_lossy().into_owned(),
        phase: RedoRetentionJournalPhase::HistoryApplied,
        history_before,
        history_after: history,
        cleanup_roots,
    };
    write_redo_retention_journal(&journal_path, &applied)?;
    Ok(applied)
}

pub(super) fn persist_redo_retaining_stashes_at_path(
    history_path: &Path,
    discarded_at: &str,
    max_entries: usize,
    mut cleanup_roots: Vec<PathBuf>,
) -> Result<Vec<PathBuf>, UndoError> {
    let history_before = read_history(history_path)?;
    let mut history = history_before.clone();
    let mut current_cleanup_roots =
        discard_redo_retaining_stashes(&mut history, discarded_at, max_entries)?;
    let mut cleanup_paths = cleanup_roots.iter().cloned().collect();
    for cleanup_root in current_cleanup_roots.drain(..) {
        add_cleanup_root(&mut cleanup_roots, &mut cleanup_paths, cleanup_root);
    }
    let journal_path = redo_retention_journal_path(history_path);
    write_redo_retention_journal(
        &journal_path,
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::Prepared,
            history_before: history_before.clone(),
            history_after: history.clone(),
            cleanup_roots: cleanup_roots.clone(),
        },
    )?;
    write_history(history_path, &history)?;
    write_redo_retention_journal(
        &journal_path,
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::HistoryApplied,
            history_before,
            history_after: history.clone(),
            cleanup_roots: cleanup_roots.clone(),
        },
    )?;
    remove_redo_retention_journal(&journal_path)?;
    Ok(cleanup_roots)
}

pub fn discard_redo_retaining_stashes_at_path(
    history_path: impl AsRef<Path>,
    discarded_at: &str,
    max_entries: usize,
) -> Result<Vec<PathBuf>, UndoError> {
    let history_path = history_path.as_ref();
    let cleanup_roots = recover_redo_retention_if_present(history_path)?;
    persist_redo_retaining_stashes_at_path(history_path, discarded_at, max_entries, cleanup_roots)
}

pub fn discard_redo_retaining_stashes_and_cleanup_with_lock(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
    discarded_at: &str,
    max_entries: usize,
) -> Result<(), RedoRetentionTransactionError> {
    discard_redo_retaining_stashes_and_cleanup_with_lock_options(
        history_path,
        lock_dir,
        snapshot_root,
        discarded_at,
        max_entries,
        LockOptions::default(),
    )
}

pub(super) fn discard_redo_retaining_stashes_and_cleanup_with_lock_options(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
    discarded_at: &str,
    max_entries: usize,
    lock_options: impl Into<LockOptions>,
) -> Result<(), RedoRetentionTransactionError> {
    let mut lock = LockGuard::acquire_with_options(lock_dir, lock_options)
        .map_err(RedoRetentionTransactionError::Acquire)?;
    let operation_result = (|| {
        let history_path = history_path.as_ref();
        let cleanup_roots = load_and_apply_redo_retention_journal_if_present(history_path)?
            .map(|journal| journal.cleanup_roots)
            .unwrap_or_default();
        let applied = persist_redo_retaining_stashes_journal_at_path(
            history_path,
            snapshot_root.as_ref(),
            discarded_at,
            max_entries,
            cleanup_roots,
        )?;
        drain_cleanup_roots_with_journal(history_path, snapshot_root.as_ref(), applied)?;
        Ok(())
    })();
    let release_result = lock.release();
    match (operation_result, release_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(operation), Ok(())) => Err(RedoRetentionTransactionError::Operation(Box::new(
            operation,
        ))),
        (Ok(()), Err(release)) => Err(RedoRetentionTransactionError::Release(release)),
        (Err(operation), Err(release)) => Err(RedoRetentionTransactionError::OperationAndRelease {
            operation: Box::new(operation),
            release,
        }),
    }
}

pub fn discard_redo_retaining_stashes_and_cleanup_at_path(
    history_path: impl AsRef<Path>,
    snapshot_root: impl AsRef<Path>,
    discarded_at: &str,
    max_entries: usize,
) -> Result<(), UndoError> {
    let cleanup_roots =
        discard_redo_retaining_stashes_at_path(history_path, discarded_at, max_entries)?;
    let cleanup_roots = rebase_cleanup_roots(snapshot_root.as_ref(), cleanup_roots)?;
    cleanup_snapshot_roots(snapshot_root, &cleanup_roots)
}

pub(super) fn rebase_cleanup_roots(
    snapshot_root: &Path,
    cleanup_roots: Vec<PathBuf>,
) -> Result<Vec<PathBuf>, UndoError> {
    let mut rebased = Vec::with_capacity(cleanup_roots.len());
    for cleanup_root in cleanup_roots {
        let value = cleanup_root.to_str().ok_or_else(|| {
            validation(
                &cleanup_root,
                "cleanupRoot",
                "path must be valid UTF-8".to_owned(),
            )
        })?;
        let name = value.rsplit(['/', '\\']).next().ok_or_else(|| {
            validation(
                &cleanup_root,
                "cleanupRoot",
                "path must name a snapshot directory".to_owned(),
            )
        })?;
        if name.is_empty() || name == "." || name == ".." {
            return Err(validation(
                &cleanup_root,
                "cleanupRoot",
                "path must name a snapshot directory".to_owned(),
            ));
        }
        rebased.push(snapshot_root.join(name));
    }
    Ok(rebased)
}

pub(super) fn validate_cleanup_roots(
    snapshot_root: &Path,
    cleanup_roots: &[PathBuf],
) -> Result<Vec<PathBuf>, UndoError> {
    let mut validated_roots = Vec::with_capacity(cleanup_roots.len());
    for cleanup_root in cleanup_roots {
        let relative = cleanup_root.strip_prefix(snapshot_root).map_err(|_| {
            validation(
                cleanup_root,
                "cleanupRoot",
                "path must be a non-empty child of snapshot root".to_owned(),
            )
        })?;
        if relative.as_os_str().is_empty()
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::CurDir
                        | Component::ParentDir
                        | Component::RootDir
                        | Component::Prefix(_)
                )
            })
        {
            return Err(validation(
                cleanup_root,
                "cleanupRoot",
                "path must be a non-empty child of snapshot root".to_owned(),
            ));
        }
        validated_roots.push(cleanup_root.clone());
    }
    Ok(validated_roots)
}

pub fn cleanup_snapshot_roots(
    snapshot_root: impl AsRef<Path>,
    cleanup_roots: &[PathBuf],
) -> Result<(), UndoError> {
    let _sample = crate::perf::sample("undo:remove-snapshots");
    let snapshot_root = snapshot_root.as_ref();
    let validated_roots = validate_cleanup_roots(snapshot_root, cleanup_roots)?;

    for cleanup_root in &validated_roots {
        match fs::symlink_metadata(cleanup_root) {
            Ok(metadata) if metadata.is_dir() || image::is_recovery_image(cleanup_root) => {}
            Ok(_) => return Err(not_a_snapshot(cleanup_root)),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(UndoError::SnapshotCleanupIo {
                    path: cleanup_root.clone(),
                    operation: "remove",
                    source,
                });
            }
        }
    }

    for cleanup_root in &validated_roots {
        let removed = if cleanup_root.is_file() {
            fs::remove_file(cleanup_root)
        } else {
            fs::remove_dir_all(cleanup_root)
        };
        match removed {
            Ok(()) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(UndoError::SnapshotCleanupIo {
                    path: cleanup_root.clone(),
                    operation: "remove",
                    source,
                });
            }
        }
    }
    unpin_images(snapshot_root, &validated_roots)
}

fn not_a_snapshot(path: &Path) -> UndoError {
    UndoError::SnapshotCleanupIo {
        path: path.to_path_buf(),
        operation: "remove",
        source: io::Error::new(
            io::ErrorKind::InvalidInput,
            "cleanup root is not a recovery image or a directory",
        ),
    }
}

pub fn scan_undo_hygiene(
    workspace_root: impl AsRef<Path>,
    now_ms: u128,
    grace_ms: u128,
) -> Result<UndoHygieneScan, UndoError> {
    Ok(inspect_undo_hygiene(workspace_root.as_ref(), now_ms, grace_ms)?.scan)
}

pub fn reclaim_undo_hygiene(
    workspace_root: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    now_ms: u128,
    grace_ms: u128,
) -> Result<UndoHygieneReclaim, UndoHygieneTransactionError> {
    reclaim_undo_hygiene_with_lock_options(
        workspace_root,
        lock_dir,
        now_ms,
        grace_ms,
        LockOptions::default(),
    )
}

pub(super) fn reclaim_undo_hygiene_with_lock_options(
    workspace_root: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    now_ms: u128,
    grace_ms: u128,
    lock_options: impl Into<LockOptions>,
) -> Result<UndoHygieneReclaim, UndoHygieneTransactionError> {
    let mut lock = LockGuard::acquire_with_options(lock_dir, lock_options)
        .map_err(UndoHygieneTransactionError::Acquire)?;
    let operation_result = (|| {
        let inspection = inspect_undo_hygiene(workspace_root.as_ref(), now_ms, grace_ms)?;
        let mut removed_objects = 0;
        let mut reclaimed_bytes = 0;
        let mut errors = Vec::new();

        for candidate in inspection.candidates {
            let result = match candidate.kind {
                HygieneCandidateKind::SnapshotDir => remove_hygiene_tree_and_count(&candidate.path),
                HygieneCandidateKind::TempFile => remove_hygiene_file(&candidate.path),
            };
            match result {
                Ok(bytes) => {
                    removed_objects += 1;
                    reclaimed_bytes += bytes;
                }
                Err(error) => errors.push(error.to_string()),
            }
        }

        Ok(UndoHygieneReclaim {
            scan: inspection.scan,
            removed_objects,
            reclaimed_bytes,
            errors,
        })
    })();
    let release_result = lock.release();
    match (operation_result, release_result) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(operation), Ok(())) => {
            Err(UndoHygieneTransactionError::Operation(Box::new(operation)))
        }
        (Ok(_), Err(release)) => Err(UndoHygieneTransactionError::Release(release)),
        (Err(operation), Err(release)) => Err(UndoHygieneTransactionError::OperationAndRelease {
            operation: Box::new(operation),
            release,
        }),
    }
}

pub(super) struct UndoHygieneInspection {
    scan: UndoHygieneScan,
    candidates: Vec<UndoHygieneCandidate>,
}

pub(super) struct UndoHygieneCandidate {
    path: PathBuf,
    kind: HygieneCandidateKind,
}

pub(super) enum HygieneCandidateKind {
    SnapshotDir,
    TempFile,
}

pub(super) fn inspect_undo_hygiene(
    workspace_root: &Path,
    now_ms: u128,
    grace_ms: u128,
) -> Result<UndoHygieneInspection, UndoError> {
    let history_path = undo_history_path(workspace_root);
    let history = read_history(&history_path)?;
    let mut reachable = HashSet::new();
    for operation in history.undo.iter().chain(history.redo.iter()) {
        add_reachable_snapshot_reference(&mut reachable, &operation.before);
        add_reachable_snapshot_reference(&mut reachable, &operation.after);
        if let Some(stash) = &operation.stash {
            add_reachable_snapshot_reference(&mut reachable, stash);
        }
    }
    if let Some(stashes) = &history.stashes {
        for entry in stashes {
            add_reachable_snapshot_reference(&mut reachable, &entry.stash);
        }
    }

    let snapshot_root = snapshot_root(workspace_root);
    let undo_dir = history_path
        .parent()
        .ok_or_else(|| hygiene_validation(&history_path, "history path has no parent"))?;
    let mut scan = UndoHygieneScan {
        grace_ms,
        orphan_snapshot_dirs: 0,
        pending_orphan_snapshot_dirs: 0,
        stale_temp_files: 0,
        pending_temp_files: 0,
    };
    let mut candidates = Vec::new();

    if snapshot_root.exists() {
        for entry in fs::read_dir(&snapshot_root).map_err(|source| UndoError::HygieneIo {
            path: snapshot_root.clone(),
            operation: "read",
            source,
        })? {
            let entry = entry.map_err(|source| UndoError::HygieneIo {
                path: snapshot_root.clone(),
                operation: "read",
                source,
            })?;
            let kind = entry.file_type().map_err(|source| UndoError::HygieneIo {
                path: entry.path(),
                operation: "inspect",
                source,
            })?;
            if !(kind.is_dir() || kind.is_file())
                || reachable.contains(&entry.file_name().to_string_lossy().into_owned())
            {
                continue;
            }
            let path = entry.path();
            let created_at_ms = snapshot_created_at_ms(&path)?;
            if now_ms.saturating_sub(created_at_ms) < grace_ms {
                scan.pending_orphan_snapshot_dirs += 1;
            } else {
                scan.orphan_snapshot_dirs += 1;
                candidates.push(UndoHygieneCandidate {
                    path,
                    kind: HygieneCandidateKind::SnapshotDir,
                });
            }
        }
    }

    if undo_dir.exists() {
        for entry in fs::read_dir(undo_dir).map_err(|source| UndoError::HygieneIo {
            path: undo_dir.to_path_buf(),
            operation: "read",
            source,
        })? {
            let entry = entry.map_err(|source| UndoError::HygieneIo {
                path: undo_dir.to_path_buf(),
                operation: "read",
                source,
            })?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(created_at_ms) = history_temp_created_at_ms(&file_name) else {
                continue;
            };
            if !entry
                .file_type()
                .map_err(|source| UndoError::HygieneIo {
                    path: entry.path(),
                    operation: "inspect",
                    source,
                })?
                .is_file()
            {
                continue;
            }
            if now_ms.saturating_sub(created_at_ms) < grace_ms {
                scan.pending_temp_files += 1;
            } else {
                scan.stale_temp_files += 1;
                candidates.push(UndoHygieneCandidate {
                    path: entry.path(),
                    kind: HygieneCandidateKind::TempFile,
                });
            }
        }
    }

    Ok(UndoHygieneInspection { scan, candidates })
}

pub(super) fn add_reachable_snapshot_reference(
    reachable: &mut HashSet<String>,
    snapshot: &UndoSnapshotRef,
) {
    for reference in [&snapshot.file, &snapshot.rel] {
        if let Some(name) = reference.rsplit(['/', '\\']).next() {
            if !name.is_empty() {
                reachable.insert(name.to_owned());
            }
        }
    }
}

pub(super) fn snapshot_created_at_ms(path: &Path) -> Result<u128, UndoError> {
    if let Ok((manifest, _)) = read_snapshot_manifest_metadata(path) {
        if let Some(created_at_ms) = parse_timestamp_ms(&manifest.created_at) {
            return Ok(created_at_ms);
        }
    }
    let modified = fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .map_err(|source| UndoError::HygieneIo {
            path: path.to_path_buf(),
            operation: "inspect",
            source,
        })?;
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .map_err(|source| UndoError::HygieneIo {
            path: path.to_path_buf(),
            operation: "inspect",
            source: io::Error::new(io::ErrorKind::InvalidData, source),
        })
}

pub(super) fn parse_timestamp_ms(value: &str) -> Option<u128> {
    if let Ok(milliseconds) = value.parse::<u128>() {
        return Some(milliseconds);
    }
    let (date, time) = value.split_once('T')?;
    let mut date_parts = date.split('-');
    let year = date_parts.next()?.parse::<i64>().ok()?;
    let month = date_parts.next()?.parse::<u32>().ok()?;
    let day = date_parts.next()?.parse::<u32>().ok()?;
    if date_parts.next().is_some() {
        return None;
    }

    let time = time.strip_suffix('Z')?;
    let mut time_parts = time.split(':');
    let hour = time_parts.next()?.parse::<u32>().ok()?;
    let minute = time_parts.next()?.parse::<u32>().ok()?;
    let seconds = time_parts.next()?;
    if time_parts.next().is_some() {
        return None;
    }
    let (second_text, fraction_text) = seconds.split_once('.').unwrap_or((seconds, ""));
    let second = second_text.parse::<u32>().ok()?;
    let fraction = if fraction_text.is_empty() {
        0
    } else {
        let digits = fraction_text.as_bytes();
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let mut milliseconds = fraction_text
            .chars()
            .take(3)
            .collect::<String>()
            .parse::<u32>()
            .ok()?;
        if fraction_text.len() == 1 {
            milliseconds *= 100;
        } else if fraction_text.len() == 2 {
            milliseconds *= 10;
        }
        milliseconds
    };
    if month == 0 || month > 12 || day == 0 || day > 31 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let total_ms = i128::from(days)
        .checked_mul(86_400_000)?
        .checked_add(i128::from(hour) * 3_600_000)?
        .checked_add(i128::from(minute) * 60_000)?
        .checked_add(i128::from(second) * 1_000)?
        .checked_add(i128::from(fraction))?;
    u128::try_from(total_ms).ok()
}

pub(super) fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let year = year.checked_sub(i64::from(month <= 2))?;
    let era = if year >= 0 {
        year / 400
    } else {
        (year - 399) / 400
    };
    let year_of_era = year - era * 400;
    let month_prime = i64::from(month) + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era.checked_mul(146_097)?
        .checked_add(day_of_era)?
        .checked_sub(719_468)
}

pub(super) fn history_temp_created_at_ms(name: &str) -> Option<u128> {
    let suffix = name.strip_prefix("history.json.tmp.")?;
    let (timestamp, counter) = suffix.split_once('.')?;
    if counter.is_empty() || !counter.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let timestamp = timestamp.parse::<u128>().ok()?;
    if timestamp > 100_000_000_000_000 {
        timestamp.checked_div(1_000_000)
    } else {
        Some(timestamp)
    }
}

pub(super) fn remove_hygiene_file(path: &Path) -> Result<u64, UndoError> {
    let bytes = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.len(),
        Err(source) if source.kind() == io::ErrorKind::NotFound => 0,
        Err(source) => {
            return Err(UndoError::HygieneIo {
                path: path.to_path_buf(),
                operation: "inspect",
                source,
            });
        }
    };
    match fs::remove_file(path) {
        Ok(()) => Ok(bytes),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(bytes),
        Err(source) => Err(UndoError::HygieneIo {
            path: path.to_path_buf(),
            operation: "remove",
            source,
        }),
    }
}

pub(super) fn remove_hygiene_tree_and_count(path: &Path) -> Result<u64, UndoError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(source) => {
            return Err(UndoError::HygieneIo {
                path: path.to_path_buf(),
                operation: "inspect",
                source,
            });
        }
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return remove_hygiene_file(path);
    }
    let mut bytes = 0;
    for entry in fs::read_dir(path).map_err(|source| UndoError::HygieneIo {
        path: path.to_path_buf(),
        operation: "read",
        source,
    })? {
        let entry = entry.map_err(|source| UndoError::HygieneIo {
            path: path.to_path_buf(),
            operation: "read",
            source,
        })?;
        bytes += remove_hygiene_tree_and_count(&entry.path())?;
    }
    match fs::remove_dir(path) {
        Ok(()) => Ok(bytes),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(bytes),
        Err(source) => Err(UndoError::HygieneIo {
            path: path.to_path_buf(),
            operation: "remove",
            source,
        }),
    }
}

pub(super) fn hygiene_validation(path: &Path, reason: &str) -> UndoError {
    UndoError::Validation {
        path: path.to_path_buf(),
        field: "undoHygiene",
        reason: reason.to_owned(),
    }
}

pub(super) fn register_stash_identity(
    event_ids: &mut HashSet<String>,
    stash_paths: &mut HashSet<PathBuf>,
    entry: &UndoStashEntry,
) -> Result<(), UndoError> {
    if !event_ids.insert(entry.event_id.clone()) {
        return Err(UndoError::DuplicateStashIdentity {
            identity: format!("eventId:{}", entry.event_id),
        });
    }
    let stash_path = PathBuf::from(&entry.stash.file);
    if !stash_paths.insert(stash_path) {
        return Err(UndoError::DuplicateStashIdentity {
            identity: format!("stash:{}", entry.stash.file),
        });
    }
    Ok(())
}

pub(super) fn add_cleanup_root(
    cleanup_roots: &mut Vec<PathBuf>,
    cleanup_paths: &mut HashSet<PathBuf>,
    path: PathBuf,
) {
    if cleanup_paths.insert(path.clone()) {
        cleanup_roots.push(path);
    }
}

pub(super) fn history_top<'a>(
    history: &'a UndoHistory,
    direction: HistoryDirection,
    event_id: &str,
) -> Result<&'a UndoOperation, HistoryMoveError> {
    if event_id.is_empty() {
        return Err(HistoryMoveError::MissingEventId { direction });
    }

    let stack = match direction {
        HistoryDirection::Undo => &history.undo,
        HistoryDirection::Redo => &history.redo,
    };
    let expected = stack
        .last()
        .ok_or(HistoryMoveError::EmptyHistory { direction })?;
    if expected.event_id != event_id {
        return Err(HistoryMoveError::EventMismatch {
            direction,
            requested: event_id.to_owned(),
            expected: expected.event_id.clone(),
        });
    }
    Ok(expected)
}

pub(super) fn direction_name(direction: HistoryDirection) -> &'static str {
    match direction {
        HistoryDirection::Undo => "undo",
        HistoryDirection::Redo => "redo",
    }
}
