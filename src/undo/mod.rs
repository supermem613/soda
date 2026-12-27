use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::locks::{LockError, LockGuard, LockOptions, LockReleaseError};
use crate::sidecar::{self, SidecarError};
pub const UNDO_VERSION: u32 = 1;
pub const SNAPSHOT_VERSION: u32 = 1;
pub const SNAPSHOT_KIND: &str = "soda-undo-snapshot";
pub const HISTORY_RESTORE_JOURNAL_VERSION: u32 = 1;
pub const REDO_RETENTION_JOURNAL_VERSION: u32 = 1;
/// Measured on active repo after excluding derived files: avg snapshot is 250 KiB (max 2.4 MiB).
/// Retaining 25 undo entries (50 snapshots) and capping at 128 MiB covers typical work (~12.5 MiB)
/// with generous headroom for large edits while avoiding multi-hundred-MiB accumulation.
pub const DEFAULT_UNDO_MAX_ENTRIES: usize = 25;
pub const DEFAULT_UNDO_MAX_BYTES: u64 = 128 * 1024 * 1024;
pub const DEFAULT_UNDO_MIN_ENTRIES: usize = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UndoRetention {
    pub max_entries: usize,
    pub max_bytes: u64,
    pub min_entries: usize,
}

impl Default for UndoRetention {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_UNDO_MAX_ENTRIES,
            max_bytes: DEFAULT_UNDO_MAX_BYTES,
            min_entries: DEFAULT_UNDO_MIN_ENTRIES,
        }
    }
}

pub fn read_undo_retention(workspace_root: impl AsRef<Path>) -> Result<UndoRetention, UndoError> {
    let config_path = workspace_root.as_ref().join("config.json");
    let (config, exists) = sidecar::read_json_strict(&config_path, Value::Null)?;
    if !exists {
        return Ok(UndoRetention::default());
    }
    let undo = config
        .get("journal")
        .and_then(Value::as_object)
        .and_then(|journal| journal.get("undo"))
        .and_then(Value::as_object);
    let defaults = UndoRetention::default();
    Ok(UndoRetention {
        max_entries: positive_usize(
            undo.and_then(|values| values.get("maxEntries")),
            defaults.max_entries,
        ),
        max_bytes: positive_u64(
            undo.and_then(|values| values.get("maxBytes")),
            defaults.max_bytes,
        ),
        min_entries: positive_usize(
            undo.and_then(|values| values.get("minEntries")),
            defaults.min_entries,
        ),
    })
}

fn positive_usize(value: Option<&Value>, fallback: usize) -> usize {
    usize::try_from(positive_u64(value, fallback as u64)).unwrap_or(fallback)
}

fn positive_u64(value: Option<&Value>, fallback: u64) -> u64 {
    let parsed = match value {
        Some(Value::Number(value)) => value.as_u64(),
        Some(Value::String(value)) => value.parse::<u64>().ok(),
        _ => None,
    };
    parsed.filter(|value| *value > 0).unwrap_or(fallback)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotHashEntry {
    pub name: String,
    pub bytes: Vec<u8>,
}

impl SnapshotHashEntry {
    pub fn new(name: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            bytes: bytes.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UndoHistory {
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    pub version: u32,
    pub undo: Vec<UndoOperation>,
    pub redo: Vec<UndoOperation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stashes: Option<Vec<UndoStashEntry>>,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            stashes: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UndoOperation {
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    #[serde(rename = "eventId")]
    pub event_id: String,
    pub command: String,
    pub argv: Vec<String>,
    pub worktree: String,
    pub status: UndoStatus,
    #[serde(rename = "recordedAt")]
    pub recorded_at: String,
    pub before: UndoSnapshotRef,
    pub after: UndoSnapshotRef,
    #[serde(rename = "worktreeExtra", skip_serializing_if = "Option::is_none")]
    pub worktree_extra: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stash: Option<UndoSnapshotRef>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UndoStatus {
    Ok,
    Error,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UndoStashEntry {
    #[serde(rename = "eventId")]
    pub event_id: String,
    pub command: String,
    #[serde(rename = "recordedAt")]
    pub recorded_at: String,
    #[serde(rename = "discardedAt")]
    pub discarded_at: String,
    pub stash: UndoSnapshotRef,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UndoSnapshotRef {
    pub file: String,
    pub rel: String,
    #[serde(rename = "stateHash")]
    pub state_hash: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SnapshotManifest {
    pub version: u32,
    pub kind: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "repoRoot")]
    pub repo_root: String,
    pub worktree: String,
    pub head: Option<String>,
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    #[serde(rename = "stateHash")]
    pub state_hash: String,
    #[serde(rename = "workspaceFiles")]
    pub workspace_files: Vec<UndoSnapshotRef>,
    #[serde(rename = "worktreeFiles")]
    pub worktree_files: Vec<UndoSnapshotRef>,
    #[serde(
        rename = "deletedWorktreeFiles",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub deleted_worktree_files: Vec<String>,
    pub sidequests: Vec<UndoSnapshotRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotFileCounts {
    workspace_files: usize,
    worktree_files: usize,
    sidequests: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UndoHygieneScan {
    pub grace_ms: u128,
    pub orphan_snapshot_dirs: usize,
    pub pending_orphan_snapshot_dirs: usize,
    pub stale_temp_files: usize,
    pub pending_temp_files: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UndoHygieneReclaim {
    pub scan: UndoHygieneScan,
    pub removed_objects: usize,
    pub reclaimed_bytes: u64,
    pub errors: Vec<String>,
}

#[derive(Debug)]
pub enum UndoHygieneTransactionError {
    Acquire(LockError),
    Operation(Box<UndoError>),
    Release(LockReleaseError),
    OperationAndRelease {
        operation: Box<UndoError>,
        release: LockReleaseError,
    },
}

impl fmt::Display for UndoHygieneTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Acquire(error) => error.fmt(formatter),
            Self::Operation(error) => error.fmt(formatter),
            Self::Release(error) => error.fmt(formatter),
            Self::OperationAndRelease { operation, release } => write!(
                formatter,
                "undo hygiene operation failed: {operation}; lock release failed: {release}"
            ),
        }
    }
}

impl std::error::Error for UndoHygieneTransactionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Acquire(error) => Some(error),
            Self::Operation(error) => Some(error),
            Self::Release(error) => Some(error),
            Self::OperationAndRelease { operation, .. } => Some(operation),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotLabel {
    Before,
    After,
    Current,
}

impl SnapshotLabel {
    fn suffix(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
            Self::Current => "current",
        }
    }
}

#[derive(Debug)]
pub enum UndoError {
    Sidecar(SidecarError),
    Validation {
        path: PathBuf,
        field: &'static str,
        reason: String,
    },
    UnsafeEventId {
        event_id: String,
        reason: String,
    },
    DuplicateStashIdentity {
        identity: String,
    },
    MissingSnapshotManifest {
        path: PathBuf,
    },
    MissingHistoryRestoreJournal {
        path: PathBuf,
    },
    MissingRedoRetentionJournal {
        path: PathBuf,
    },
    JournalIo {
        path: PathBuf,
        operation: &'static str,
        source: io::Error,
    },
    RedoRetentionJournalIo {
        path: PathBuf,
        operation: &'static str,
        source: io::Error,
    },
    SnapshotCleanupIo {
        path: PathBuf,
        operation: &'static str,
        source: io::Error,
    },
    HygieneIo {
        path: PathBuf,
        operation: &'static str,
        source: io::Error,
    },
    RedoRetentionRecoveryConflict {
        path: PathBuf,
        reason: &'static str,
    },
}

impl fmt::Display for UndoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sidecar(error) => error.fmt(formatter),
            Self::Validation {
                path,
                field,
                reason,
            } => write!(
                formatter,
                "invalid undo field {field} at {}: {reason}",
                path.display()
            ),
            Self::UnsafeEventId { event_id, reason } => {
                write!(formatter, "unsafe undo event id {event_id:?}: {reason}")
            }
            Self::DuplicateStashIdentity { identity } => {
                write!(formatter, "duplicate retained stash identity {identity:?}")
            }
            Self::MissingSnapshotManifest { path } => {
                write!(
                    formatter,
                    "snapshot manifest is missing at {}",
                    path.display()
                )
            }
            Self::MissingHistoryRestoreJournal { path } => {
                write!(
                    formatter,
                    "history restore journal is missing at {}",
                    path.display()
                )
            }
            Self::MissingRedoRetentionJournal { path } => {
                write!(
                    formatter,
                    "redo retention journal is missing at {}",
                    path.display()
                )
            }
            Self::JournalIo {
                path,
                operation,
                source,
            } => write!(
                formatter,
                "could not {operation} history restore journal {}: {source}",
                path.display()
            ),
            Self::RedoRetentionJournalIo {
                path,
                operation,
                source,
            } => write!(
                formatter,
                "could not {operation} redo retention journal {}: {source}",
                path.display()
            ),
            Self::SnapshotCleanupIo {
                path,
                operation,
                source,
            } => write!(
                formatter,
                "could not {operation} snapshot cleanup root {}: {source}",
                path.display()
            ),
            Self::HygieneIo {
                path,
                operation,
                source,
            } => write!(
                formatter,
                "could not {operation} undo hygiene path {}: {source}",
                path.display()
            ),
            Self::RedoRetentionRecoveryConflict { path, reason } => {
                write!(
                    formatter,
                    "redo retention recovery conflict at {}: {reason}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for UndoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sidecar(error) => Some(error),
            Self::JournalIo { source, .. }
            | Self::RedoRetentionJournalIo { source, .. }
            | Self::SnapshotCleanupIo { source, .. }
            | Self::HygieneIo { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<SidecarError> for UndoError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

pub fn undo_history_path(workspace_root: impl AsRef<Path>) -> PathBuf {
    workspace_root
        .as_ref()
        .join("journal")
        .join("undo")
        .join("history.json")
}

pub fn snapshot_root(workspace_root: impl AsRef<Path>) -> PathBuf {
    workspace_root
        .as_ref()
        .join("journal")
        .join("undo")
        .join("snapshots")
}

pub fn snapshot_path(
    workspace_root: impl AsRef<Path>,
    event_id: &str,
    label: SnapshotLabel,
) -> Result<PathBuf, UndoError> {
    validate_event_id(event_id)?;
    Ok(snapshot_root(workspace_root).join(format!("{event_id}-{}", label.suffix())))
}

pub fn validate_event_id(event_id: &str) -> Result<(), UndoError> {
    if event_id.is_empty() {
        return Err(unsafe_event_id(event_id, "event id is empty"));
    }
    if event_id == "." || event_id == ".." {
        return Err(unsafe_event_id(
            event_id,
            "dot path components are not allowed",
        ));
    }
    if event_id.contains('\0') {
        return Err(unsafe_event_id(event_id, "NUL is not allowed"));
    }
    if event_id
        .chars()
        .any(|character| matches!(character, '/' | '\\' | ':'))
    {
        return Err(unsafe_event_id(
            event_id,
            "path separators and drive prefixes are not allowed",
        ));
    }
    let path = Path::new(event_id);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
    {
        return Err(unsafe_event_id(event_id, "absolute paths are not allowed"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(unsafe_event_id(
            event_id,
            "traversal components are not allowed",
        ));
    }
    Ok(())
}

pub fn validate_archive_path(rel: &str) -> Result<(), UndoError> {
    if rel.is_empty() {
        return Err(archive_path_error(rel, "archive path is empty"));
    }
    if rel.contains('\0') {
        return Err(archive_path_error(rel, "NUL is not allowed"));
    }

    let path = Path::new(rel);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
    {
        return Err(archive_path_error(rel, "absolute paths are not allowed"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(archive_path_error(
            rel,
            "traversal components are not allowed",
        ));
    }
    Ok(())
}

pub fn hash_snapshot_entries(
    entries: impl AsRef<[SnapshotHashEntry]>,
    state_info: Option<&str>,
) -> String {
    let mut ordered: Vec<&SnapshotHashEntry> = entries.as_ref().iter().collect();
    ordered.sort_by(|left, right| left.name.cmp(&right.name));

    let mut hasher = Sha256::new();
    for entry in ordered {
        hasher.update(entry.name.as_bytes());
        hasher.update([0]);
        hasher.update(entry_hash_bytes(entry));
        hasher.update([0]);
    }
    if let Some(state) = state_info {
        hasher.update(b"state");
        hasher.update([0]);
        hasher.update(state.as_bytes());
        hasher.update([0]);
    }
    hex_digest(hasher.finalize())
}

pub fn read_history(path: impl AsRef<Path>) -> Result<UndoHistory, UndoError> {
    let path = path.as_ref();
    let (history, _) = sidecar::read_json_strict(path, UndoHistory::default())?;
    validate_history(path, &history)?;
    Ok(history)
}

pub fn write_history(path: impl AsRef<Path>, history: &UndoHistory) -> Result<(), UndoError> {
    let path = path.as_ref();
    validate_history(path, history)?;
    sidecar::write_json_atomic(path, history)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryDirection {
    Undo,
    Redo,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HistoryRestoreJournalPhase {
    Prepared,
    PayloadApplied,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HistoryRestoreJournal {
    pub version: u32,
    pub direction: HistoryDirection,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "historyPath")]
    pub history_path: String,
    #[serde(rename = "snapshotDir")]
    pub snapshot_dir: String,
    pub phase: HistoryRestoreJournalPhase,
    #[serde(rename = "historyBefore")]
    pub history_before: UndoHistory,
    #[serde(rename = "historyAfter")]
    pub history_after: UndoHistory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryRestoreRecoveryOutcome {
    Completed,
    AlreadyCompleted,
}

pub fn history_restore_journal_path(history_path: impl AsRef<Path>) -> PathBuf {
    history_path
        .as_ref()
        .with_file_name("restore-transaction.json")
}

pub fn read_history_restore_journal(
    path: impl AsRef<Path>,
) -> Result<HistoryRestoreJournal, UndoError> {
    let path = path.as_ref();
    let (journal, existed) = sidecar::read_json_strict(path, empty_history_restore_journal())?;
    if !existed {
        return Err(UndoError::MissingHistoryRestoreJournal {
            path: path.to_path_buf(),
        });
    }
    validate_history_restore_journal(path, &journal)?;
    Ok(journal)
}

pub fn write_history_restore_journal(
    path: impl AsRef<Path>,
    journal: &HistoryRestoreJournal,
) -> Result<(), UndoError> {
    let path = path.as_ref();
    validate_history_restore_journal(path, journal)?;
    sidecar::write_json_atomic(path, journal)?;
    Ok(())
}

pub fn recover_history_restore(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
) -> Result<HistoryRestoreRecoveryOutcome, HistoryRestoreTransactionError> {
    let history_path = history_path.as_ref().to_path_buf();
    read_supported_history_restore_journal(&history_path)?;
    let mut lock = LockGuard::acquire(lock_dir).map_err(HistoryRestoreTransactionError::Acquire)?;
    let journal_path = history_restore_journal_path(&history_path);
    let journal = read_supported_history_restore_journal(&history_path)?;
    let history = read_history(&history_path).map_err(HistoryRestoreTransactionError::History)?;

    if journal.phase != HistoryRestoreJournalPhase::PayloadApplied {
        return Err(HistoryRestoreTransactionError::RecoveryConflict {
            path: journal_path,
            reason: "payload completion was not durably recorded",
        });
    }
    if history == journal.history_after {
        remove_history_restore_journal(&journal_path)
            .map_err(HistoryRestoreTransactionError::Cleanup)?;
        lock.release()
            .map_err(HistoryRestoreTransactionError::Release)?;
        return Ok(HistoryRestoreRecoveryOutcome::AlreadyCompleted);
    }

    if history != journal.history_before {
        return Err(HistoryRestoreTransactionError::RecoveryConflict {
            path: history_path,
            reason: "history changed outside the recorded restore transaction",
        });
    }

    write_history(&history_path, &journal.history_after)
        .map_err(HistoryRestoreTransactionError::Write)?;
    remove_history_restore_journal(&journal_path)
        .map_err(HistoryRestoreTransactionError::Cleanup)?;
    lock.release()
        .map_err(HistoryRestoreTransactionError::Release)?;
    Ok(HistoryRestoreRecoveryOutcome::Completed)
}

#[derive(Debug, Eq, PartialEq)]
pub enum HistoryMoveError {
    MissingEventId {
        direction: HistoryDirection,
    },
    EmptyHistory {
        direction: HistoryDirection,
    },
    EventMismatch {
        direction: HistoryDirection,
        requested: String,
        expected: String,
    },
    MissingDriftSnapshot {
        direction: HistoryDirection,
        expected: String,
        actual: String,
    },
    DriftSnapshotMismatch {
        direction: HistoryDirection,
        expected: String,
        actual: String,
    },
    DriftSnapshotConflict {
        direction: HistoryDirection,
        event_id: String,
    },
}

impl fmt::Display for HistoryMoveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEventId { direction } => {
                write!(
                    formatter,
                    "{} requires an event id",
                    direction_name(*direction)
                )
            }
            Self::EmptyHistory { direction } => {
                write!(formatter, "nothing to {}", direction_name(*direction))
            }
            Self::EventMismatch {
                direction,
                requested,
                expected,
            } => write!(
                formatter,
                "event id {requested:?} does not match the next {}able event {expected:?}",
                direction_name(*direction)
            ),
            Self::MissingDriftSnapshot {
                direction,
                expected,
                actual,
            } => write!(
                formatter,
                "{} detected workspace drift from {expected:?} to {actual:?}, but no current snapshot was provided",
                direction_name(*direction)
            ),
            Self::DriftSnapshotMismatch {
                direction,
                expected,
                actual,
            } => write!(
                formatter,
                "{} current snapshot hash {actual:?} does not match the current state hash {expected:?}",
                direction_name(*direction)
            ),
            Self::DriftSnapshotConflict {
                direction,
                event_id,
            } => write!(
                formatter,
                "{} cannot preserve another drift snapshot for event {event_id:?}",
                direction_name(*direction)
            ),
        }
    }
}

impl std::error::Error for HistoryMoveError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryRestorePlan {
    pub direction: HistoryDirection,
    pub operation: UndoOperation,
    pub snapshot_dir: PathBuf,
    pub manifest: SnapshotManifest,
}

#[derive(Debug)]
pub enum HistoryRestorePlanError {
    History(HistoryMoveError),
    Manifest(UndoError),
}

impl fmt::Display for HistoryRestorePlanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::History(error) => error.fmt(formatter),
            Self::Manifest(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for HistoryRestorePlanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::History(error) => Some(error),
            Self::Manifest(error) => Some(error),
        }
    }
}

impl From<HistoryMoveError> for HistoryRestorePlanError {
    fn from(error: HistoryMoveError) -> Self {
        Self::History(error)
    }
}

impl From<UndoError> for HistoryRestorePlanError {
    fn from(error: UndoError) -> Self {
        Self::Manifest(error)
    }
}

pub struct HistoryRestoreTransaction {
    lock: LockGuard,
    history_path: PathBuf,
    journal_path: PathBuf,
    history: UndoHistory,
    history_after: UndoHistory,
    plan: HistoryRestorePlan,
    pending_drift: Option<PendingHistoryDriftCapture>,
}

#[derive(Clone, Debug)]
struct PendingHistoryDriftCapture {
    direction: HistoryDirection,
    event_id: String,
    expected_state_hash: String,
    current_state_hash: String,
}

#[derive(Debug)]
pub enum HistoryRestoreTransactionError {
    Acquire(LockError),
    History(UndoError),
    Plan(HistoryRestorePlanError),
    Refresh(LockError),
    Move(HistoryMoveError),
    Write(UndoError),
    Journal(UndoError),
    Cleanup(UndoError),
    RecoveryConflict { path: PathBuf, reason: &'static str },
    Release(LockReleaseError),
}

impl fmt::Display for HistoryRestoreTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Acquire(error) | Self::Refresh(error) => error.fmt(formatter),
            Self::History(error) | Self::Write(error) => error.fmt(formatter),
            Self::Journal(error) | Self::Cleanup(error) => error.fmt(formatter),
            Self::Plan(error) => error.fmt(formatter),
            Self::Move(error) => error.fmt(formatter),
            Self::RecoveryConflict { path, reason } => {
                write!(
                    formatter,
                    "history restore recovery conflict at {}: {reason}",
                    path.display()
                )
            }
            Self::Release(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for HistoryRestoreTransactionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Acquire(error) | Self::Refresh(error) => Some(error),
            Self::History(error) | Self::Write(error) => Some(error),
            Self::Journal(error) | Self::Cleanup(error) => Some(error),
            Self::Plan(error) => Some(error),
            Self::Move(error) => Some(error),
            Self::RecoveryConflict { .. } => None,
            Self::Release(error) => Some(error),
        }
    }
}

pub fn begin_history_restore(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    direction: HistoryDirection,
    event_id: &str,
) -> Result<HistoryRestoreTransaction, HistoryRestoreTransactionError> {
    let history_path = history_path.as_ref().to_path_buf();
    preflight_history_ownership(&history_path, direction, event_id)?;
    let lock = LockGuard::acquire(lock_dir).map_err(HistoryRestoreTransactionError::Acquire)?;
    assert_history_workspace_ownership_supported(&history_path)
        .map_err(HistoryRestoreTransactionError::History)?;
    let history = read_history(&history_path).map_err(HistoryRestoreTransactionError::History)?;
    let plan = prepare_history_restore(&history, direction, event_id)
        .map_err(HistoryRestoreTransactionError::Plan)?;
    let mut history_after = history.clone();
    move_history_entry(&mut history_after, direction, event_id)
        .map_err(HistoryRestoreTransactionError::Move)?;
    let journal_path = history_restore_journal_path(&history_path);
    write_history_restore_journal(
        &journal_path,
        &HistoryRestoreJournal {
            version: HISTORY_RESTORE_JOURNAL_VERSION,
            direction,
            event_id: event_id.to_owned(),
            history_path: history_path.to_string_lossy().into_owned(),
            snapshot_dir: plan.snapshot_dir.to_string_lossy().into_owned(),
            phase: HistoryRestoreJournalPhase::Prepared,
            history_before: history.clone(),
            history_after: history_after.clone(),
        },
    )
    .map_err(HistoryRestoreTransactionError::Journal)?;
    Ok(HistoryRestoreTransaction {
        lock,
        history_path,
        journal_path,
        history,
        history_after,
        plan,
        pending_drift: None,
    })
}

pub fn begin_history_restore_with_drift(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
    direction: HistoryDirection,
    event_id: &str,
    current_state_hash: &str,
    current_snapshot: Option<UndoSnapshotRef>,
) -> Result<HistoryRestoreTransaction, HistoryRestoreTransactionError> {
    let history_path = history_path.as_ref().to_path_buf();
    preflight_history_ownership(&history_path, direction, event_id)?;
    let lock = LockGuard::acquire(lock_dir).map_err(HistoryRestoreTransactionError::Acquire)?;
    assert_history_workspace_ownership_supported(&history_path)
        .map_err(HistoryRestoreTransactionError::History)?;
    let history = read_history(&history_path).map_err(HistoryRestoreTransactionError::History)?;
    let mut history_after = history.clone();
    let transition = move_history_entry_with_drift(
        &mut history_after,
        direction,
        event_id,
        current_state_hash,
        current_snapshot,
    );
    let (plan, pending_drift) = match transition {
        Ok(transition) => (
            history_restore_plan(
                direction,
                transition.operation,
                &transition.restore_snapshot,
            )?,
            None,
        ),
        Err(HistoryMoveError::MissingDriftSnapshot {
            direction,
            expected,
            actual,
        }) => {
            let operation = history_top(&history, direction, event_id)
                .map_err(HistoryRestoreTransactionError::Move)?
                .clone();
            if operation.stash.is_some() {
                return Err(HistoryRestoreTransactionError::Move(
                    HistoryMoveError::DriftSnapshotConflict {
                        direction,
                        event_id: event_id.to_owned(),
                    },
                ));
            }
            let restore_snapshot = match direction {
                HistoryDirection::Undo => operation.before.clone(),
                HistoryDirection::Redo => operation
                    .stash
                    .clone()
                    .unwrap_or_else(|| operation.after.clone()),
            };
            (
                history_restore_plan(direction, operation, &restore_snapshot)?,
                Some(PendingHistoryDriftCapture {
                    direction,
                    event_id: event_id.to_owned(),
                    expected_state_hash: expected,
                    current_state_hash: actual,
                }),
            )
        }
        Err(error) => return Err(HistoryRestoreTransactionError::Move(error)),
    };
    let journal_path = history_restore_journal_path(&history_path);
    let transaction = HistoryRestoreTransaction {
        lock,
        history_path,
        journal_path,
        history,
        history_after,
        plan,
        pending_drift,
    };
    if transaction.pending_drift.is_none() {
        transaction.write_prepared_journal()?;
    }
    Ok(transaction)
}

impl HistoryRestoreTransaction {
    pub fn plan(&self) -> &HistoryRestorePlan {
        &self.plan
    }

    pub fn requires_drift_snapshot(&self) -> bool {
        self.pending_drift.is_some()
    }

    pub fn attach_drift_snapshot(
        &mut self,
        current_snapshot: UndoSnapshotRef,
    ) -> Result<(), HistoryRestoreTransactionError> {
        let Some(pending_drift) = self.pending_drift.clone() else {
            return Ok(());
        };
        let mut history_after = self.history.clone();
        let transition = move_history_entry_with_drift(
            &mut history_after,
            pending_drift.direction,
            &pending_drift.event_id,
            &pending_drift.current_state_hash,
            Some(current_snapshot),
        )
        .map_err(HistoryRestoreTransactionError::Move)?;
        self.history_after = history_after;
        self.plan.operation = transition.operation;
        self.pending_drift = None;
        self.write_prepared_journal()
    }

    pub fn complete_after_restore(
        mut self,
    ) -> Result<UndoOperation, HistoryRestoreTransactionError> {
        if let Some(pending_drift) = &self.pending_drift {
            return Err(HistoryRestoreTransactionError::Move(
                HistoryMoveError::MissingDriftSnapshot {
                    direction: pending_drift.direction,
                    expected: pending_drift.expected_state_hash.clone(),
                    actual: pending_drift.current_state_hash.clone(),
                },
            ));
        }
        self.lock
            .refresh()
            .map_err(HistoryRestoreTransactionError::Refresh)?;
        let journal = HistoryRestoreJournal {
            version: HISTORY_RESTORE_JOURNAL_VERSION,
            direction: self.plan.direction,
            event_id: self.plan.operation.event_id.clone(),
            history_path: self.history_path.to_string_lossy().into_owned(),
            snapshot_dir: self.plan.snapshot_dir.to_string_lossy().into_owned(),
            phase: HistoryRestoreJournalPhase::PayloadApplied,
            history_before: self.history.clone(),
            history_after: self.history_after.clone(),
        };
        write_history_restore_journal(&self.journal_path, &journal)
            .map_err(HistoryRestoreTransactionError::Journal)?;
        write_history(&self.history_path, &self.history_after)
            .map_err(HistoryRestoreTransactionError::Write)?;
        remove_history_restore_journal(&self.journal_path)
            .map_err(HistoryRestoreTransactionError::Cleanup)?;
        self.lock
            .release()
            .map_err(HistoryRestoreTransactionError::Release)?;
        Ok(self.plan.operation)
    }

    /// Removes the record of a restore that stopped before its first change.
    pub(crate) fn abandon(self) -> Result<(), HistoryRestoreTransactionError> {
        remove_history_restore_journal(&self.journal_path)
            .map_err(HistoryRestoreTransactionError::Cleanup)
    }

    fn write_prepared_journal(&self) -> Result<(), HistoryRestoreTransactionError> {
        write_history_restore_journal(
            &self.journal_path,
            &HistoryRestoreJournal {
                version: HISTORY_RESTORE_JOURNAL_VERSION,
                direction: self.plan.direction,
                event_id: self.plan.operation.event_id.clone(),
                history_path: self.history_path.to_string_lossy().into_owned(),
                snapshot_dir: self.plan.snapshot_dir.to_string_lossy().into_owned(),
                phase: HistoryRestoreJournalPhase::Prepared,
                history_before: self.history.clone(),
                history_after: self.history_after.clone(),
            },
        )
        .map_err(HistoryRestoreTransactionError::Journal)
    }
}

fn history_restore_plan(
    direction: HistoryDirection,
    operation: UndoOperation,
    restore_snapshot: &UndoSnapshotRef,
) -> Result<HistoryRestorePlan, HistoryRestoreTransactionError> {
    let snapshot_dir = PathBuf::from(&restore_snapshot.file);
    let manifest = read_snapshot_manifest(&snapshot_dir)
        .map_err(HistoryRestorePlanError::Manifest)
        .map_err(HistoryRestoreTransactionError::Plan)?;
    assert_snapshot_ownership_for_restore(&snapshot_dir, &manifest)
        .map_err(HistoryRestorePlanError::Manifest)
        .map_err(HistoryRestoreTransactionError::Plan)?;
    Ok(HistoryRestorePlan {
        direction,
        operation,
        snapshot_dir,
        manifest,
    })
}

pub fn prepare_history_restore(
    history: &UndoHistory,
    direction: HistoryDirection,
    event_id: &str,
) -> Result<HistoryRestorePlan, HistoryRestorePlanError> {
    let operation = history_top(history, direction, event_id)?.clone();
    let snapshot_ref = match direction {
        HistoryDirection::Undo => &operation.before,
        HistoryDirection::Redo => &operation.after,
    };
    let snapshot_dir = PathBuf::from(&snapshot_ref.file);
    let manifest = read_snapshot_manifest(&snapshot_dir)?;
    assert_snapshot_ownership_for_restore(&snapshot_dir, &manifest)?;
    if direction == HistoryDirection::Redo {
        if let Some(stash) = &operation.stash {
            let stash_dir = Path::new(&stash.file);
            let stash_manifest = read_snapshot_manifest(stash_dir)?;
            assert_snapshot_ownership_for_restore(stash_dir, &stash_manifest)?;
        }
    }
    Ok(HistoryRestorePlan {
        direction,
        operation,
        snapshot_dir,
        manifest,
    })
}

fn assert_history_workspace_ownership_supported(history_path: &Path) -> Result<(), UndoError> {
    if history_path.ends_with(Path::new("journal").join("undo").join("history.json")) {
        if let Some(workspace) = history_path.ancestors().nth(3) {
            assert_workspace_ownership_supported(workspace)
                .map_err(|reason| validation(history_path, "ownership", reason))?;
        }
    }
    Ok(())
}

fn assert_snapshot_ownership_for_restore(
    snapshot_dir: &Path,
    manifest: &SnapshotManifest,
) -> Result<(), UndoError> {
    assert_snapshot_ownership_supported(snapshot_dir, manifest)
        .map_err(|reason| validation(snapshot_dir, "ownership", reason))
}

fn preflight_history_ownership(
    history_path: &Path,
    direction: HistoryDirection,
    event_id: &str,
) -> Result<(), HistoryRestoreTransactionError> {
    assert_history_workspace_ownership_supported(history_path)
        .map_err(HistoryRestoreTransactionError::History)?;
    let history = read_history(history_path).map_err(HistoryRestoreTransactionError::History)?;
    let operation =
        history_top(&history, direction, event_id).map_err(HistoryRestoreTransactionError::Move)?;
    // Missing-image validation stays with the plan so drift conflicts keep their error order.
    for snapshot in [&operation.before, &operation.after]
        .into_iter()
        .chain(operation.stash.as_ref())
    {
        let location = Path::new(&snapshot.file);
        RecoveryPayload::open(location)
            .map_err(HistoryRestoreTransactionError::History)?
            .assert_ownership_supported()
            .map_err(|reason| validation(location, "ownership", reason))
            .map_err(HistoryRestoreTransactionError::History)?;
    }
    Ok(())
}

fn read_supported_history_restore_journal(
    history_path: &Path,
) -> Result<HistoryRestoreJournal, HistoryRestoreTransactionError> {
    assert_history_workspace_ownership_supported(history_path)
        .map_err(HistoryRestoreTransactionError::History)?;
    let journal = read_history_restore_journal(history_restore_journal_path(history_path))
        .map_err(HistoryRestoreTransactionError::Journal)?;
    let snapshot = Path::new(&journal.snapshot_dir);
    RecoveryPayload::open(snapshot)
        .map_err(HistoryRestoreTransactionError::History)?
        .assert_ownership_supported()
        .map_err(|reason| validation(snapshot, "ownership", reason))
        .map_err(HistoryRestoreTransactionError::History)?;
    Ok(journal)
}

pub(crate) fn assert_native_ownership_fields(
    ownership: bool,
    transition: bool,
) -> Result<(), String> {
    if ownership || transition {
        return Err(
            "native typed ownership support is required for this operation. Keep the ownership data unchanged and use current TypeScript Soda to complete or recover the operation."
                .to_owned(),
        );
    }
    Ok(())
}

pub(crate) fn assert_workspace_ownership_supported(workspace_root: &Path) -> Result<(), String> {
    let worktrees = workspace_root.join("worktrees");
    let entries = match fs::read_dir(&worktrees) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect {}: {error}", worktrees.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir()
        {
            continue;
        }
        for name in ["pending.json", "carry-journal.json"] {
            assert_ownership_file_supported(&entry.path().join(name), true)?;
        }
    }
    Ok(())
}

pub(crate) fn assert_snapshot_ownership_supported(
    snapshot_dir: &Path,
    manifest: &SnapshotManifest,
) -> Result<(), String> {
    let payload = RecoveryPayload::open(snapshot_dir).map_err(|error| error.to_string())?;
    for reference in &manifest.workspace_files {
        if payload::is_worktree_state(&reference.rel) {
            validate_archive_path(&reference.rel).map_err(|error| error.to_string())?;
            let path = payload.label(&reference.rel);
            let bytes = payload
                .read(&reference.rel)
                .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
            assert_ownership_bytes_supported(&path, &bytes)?;
        }
    }
    Ok(())
}

fn assert_ownership_file_supported(path: &Path, optional: bool) -> Result<(), String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    assert_ownership_bytes_supported(path, &bytes)
}

fn assert_ownership_bytes_supported(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
    assert_native_ownership_fields(
        value.get("ownership").is_some(),
        value.get("transition").is_some(),
    )
    .map_err(|error| format!("{}: {error}", path.display()))?;
    if path
        .file_name()
        .is_some_and(|name| name == "carry-journal.json")
    {
        if let Some(pending) = value.get("pending") {
            assert_native_ownership_fields(
                pending.get("ownership").is_some(),
                pending.get("transition").is_some(),
            )
            .map_err(|error| format!("{}:pending: {error}", path.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn canonical_json_bytes(bytes: &[u8]) -> Vec<u8> {
    let value: Value = serde_json::from_slice(bytes).unwrap_or_else(|_| serde_json::json!({}));
    match serde_json::to_vec(&value) {
        Ok(canonical) => canonical,
        Err(_) => bytes.to_vec(),
    }
}

pub fn move_history_entry(
    history: &mut UndoHistory,
    direction: HistoryDirection,
    event_id: &str,
) -> Result<UndoOperation, HistoryMoveError> {
    let expected_id = history_top(history, direction, event_id)?.event_id.clone();

    let (from, to) = match direction {
        HistoryDirection::Undo => (&mut history.undo, &mut history.redo),
        HistoryDirection::Redo => (&mut history.redo, &mut history.undo),
    };

    let Some(operation) = from.pop() else {
        return Err(HistoryMoveError::EmptyHistory { direction });
    };
    debug_assert_eq!(operation.event_id, expected_id);
    to.push(operation.clone());
    Ok(operation)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryMoveTransition {
    pub operation: UndoOperation,
    pub restore_snapshot: UndoSnapshotRef,
}

fn worktree_payload(manifest: &SnapshotManifest) -> BTreeMap<String, Option<String>> {
    let mut payload = BTreeMap::new();
    for path in &manifest.deleted_worktree_files {
        payload.insert(path.clone(), None);
    }
    for reference in &manifest.worktree_files {
        if let Some(path) = reference.rel.strip_prefix("worktree/") {
            payload.insert(path.to_owned(), Some(reference.state_hash.clone()));
        }
    }
    payload
}

fn compatible_stashed_drift(operation: &UndoOperation, current_snapshot: &UndoSnapshotRef) -> bool {
    let Ok(before) = read_snapshot_manifest(&operation.before.file) else {
        return false;
    };
    let Ok(after) = read_snapshot_manifest(&operation.after.file) else {
        return false;
    };
    let Some(stash_ref) = operation.stash.as_ref() else {
        return false;
    };
    let Ok(stash) = read_snapshot_manifest(&stash_ref.file) else {
        return false;
    };
    let Ok(current) = read_snapshot_manifest(&current_snapshot.file) else {
        return false;
    };
    let mut touched = BTreeSet::new();
    touched.extend(worktree_payload(&before).into_keys());
    touched.extend(worktree_payload(&after).into_keys());
    let stashed = worktree_payload(&stash);
    let current = worktree_payload(&current);
    let mut paths = BTreeSet::new();
    paths.extend(stashed.keys().cloned());
    paths.extend(current.keys().cloned());
    paths
        .into_iter()
        .filter(|path| !touched.contains(path))
        .all(|path| stashed.get(&path) == current.get(&path))
}

pub fn move_history_entry_with_drift(
    history: &mut UndoHistory,
    direction: HistoryDirection,
    event_id: &str,
    current_state_hash: &str,
    current_snapshot: Option<UndoSnapshotRef>,
) -> Result<HistoryMoveTransition, HistoryMoveError> {
    let top = history_top(history, direction, event_id)?;
    let expected_state_hash = match direction {
        HistoryDirection::Undo => &top.after.state_hash,
        HistoryDirection::Redo => &top.before.state_hash,
    };
    let drifted = current_state_hash != expected_state_hash;

    if drifted {
        let snapshot =
            current_snapshot
                .as_ref()
                .ok_or_else(|| HistoryMoveError::MissingDriftSnapshot {
                    direction,
                    expected: expected_state_hash.clone(),
                    actual: current_state_hash.to_owned(),
                })?;
        if snapshot.state_hash != current_state_hash {
            return Err(HistoryMoveError::DriftSnapshotMismatch {
                direction,
                expected: current_state_hash.to_owned(),
                actual: snapshot.state_hash.clone(),
            });
        }
        let compatible_stash = top
            .stash
            .as_ref()
            .zip(current_snapshot.as_ref())
            .is_some_and(|(_, snapshot)| compatible_stashed_drift(top, snapshot));
        if top.stash.is_some() && !compatible_stash {
            return Err(HistoryMoveError::DriftSnapshotConflict {
                direction,
                event_id: event_id.to_owned(),
            });
        }
    }

    let (from, to) = match direction {
        HistoryDirection::Undo => (&mut history.undo, &mut history.redo),
        HistoryDirection::Redo => (&mut history.redo, &mut history.undo),
    };
    let Some(mut operation) = from.pop() else {
        return Err(HistoryMoveError::EmptyHistory { direction });
    };
    let restore_snapshot = match direction {
        HistoryDirection::Undo => {
            if drifted && operation.stash.is_none() {
                operation.stash = current_snapshot;
            }
            operation.before.clone()
        }
        HistoryDirection::Redo => {
            let stash = operation.stash.take();
            if drifted && stash.is_none() {
                operation.stash = current_snapshot;
            }
            stash.unwrap_or_else(|| operation.after.clone())
        }
    };
    to.push(operation.clone());
    Ok(HistoryMoveTransition {
        operation,
        restore_snapshot,
    })
}

mod image;
mod manifest;
mod payload;
mod pins;
mod retention;
mod upgrade;
pub(crate) use image::{blob_id, write_recovery_image, ImageEntry};
use manifest::*;
pub(crate) use manifest::{
    append_canonical_json, inspect_legacy_undo_snapshot_manifests,
    migrate_legacy_undo_snapshot_manifests_for_doctor,
};
pub use manifest::{read_snapshot_manifest, snapshot_manifest_path, write_snapshot_manifest};
pub(crate) use payload::RecoveryPayload;
pub(crate) use pins::{pin_image, protects, remove_all_pins, unpin_images};
use retention::*;
pub use retention::{
    cleanup_snapshot_roots, discard_redo_retaining_stashes,
    discard_redo_retaining_stashes_and_cleanup_at_path,
    discard_redo_retaining_stashes_and_cleanup_with_lock, discard_redo_retaining_stashes_at_path,
    enforce_undo_retention, evict_undo_history, inspect_undo_retention,
    read_redo_retention_journal, reclaim_undo_hygiene, record_successful_mutation_with_lock,
    record_successful_mutation_with_retention, recover_redo_retaining_stashes,
    recover_redo_retaining_stashes_with_lock, redo_retention_journal_path, scan_undo_hygiene,
    write_redo_retention_journal, MutationHistoryTransactionError, RedoRetentionJournal,
    RedoRetentionJournalPhase, RedoRetentionTransactionError, UndoRetentionPrune,
    UndoRetentionScan,
};
pub(crate) use upgrade::{
    operations_to_convert, repair_undo_storage, scan_undo_storage, upgrade_undo_storage,
    UndoStorageChange,
};

#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod tests;
