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
pub const DEFAULT_UNDO_MAX_ENTRIES: usize = 50;
pub const DEFAULT_UNDO_MAX_BYTES: u64 = 1024 * 1024 * 1024;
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
            crate::snapshot::assert_workspace_ownership_supported(workspace)
                .map_err(|reason| validation(history_path, "ownership", reason))?;
        }
    }
    Ok(())
}

fn assert_snapshot_ownership_for_restore(
    snapshot_dir: &Path,
    manifest: &SnapshotManifest,
) -> Result<(), UndoError> {
    crate::snapshot::assert_snapshot_ownership_supported(snapshot_dir, manifest)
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
        let workspace = Path::new(&snapshot.file).join("workspace");
        crate::snapshot::assert_workspace_ownership_supported(&workspace)
            .map_err(|reason| validation(&workspace, "ownership", reason))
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
    let workspace = Path::new(&journal.snapshot_dir).join("workspace");
    crate::snapshot::assert_workspace_ownership_supported(&workspace)
        .map_err(|reason| validation(&workspace, "ownership", reason))
        .map_err(HistoryRestoreTransactionError::History)?;
    Ok(journal)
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

fn persist_successful_mutation_at_path(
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
        let mut cleanup_paths = cleanup_roots.iter().cloned().collect();
        for operation in evicted {
            for snapshot in [&operation.before, &operation.after] {
                add_cleanup_root(
                    &mut cleanup_roots,
                    &mut cleanup_paths,
                    PathBuf::from(&snapshot.file),
                );
            }
            if let Some(snapshot_root) = Path::new(&operation.before.file).parent() {
                add_cleanup_root(
                    &mut cleanup_roots,
                    &mut cleanup_paths,
                    snapshot_root.join(format!("{}-current", operation.event_id)),
                );
            }
            if let Some(stash) = operation.stash {
                add_cleanup_root(
                    &mut cleanup_roots,
                    &mut cleanup_paths,
                    PathBuf::from(stash.file),
                );
            }
        }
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

fn record_successful_mutation_with_policy(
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
        let applied = persist_successful_mutation_at_path(
            history_path,
            snapshot_root,
            operation,
            discarded_at,
            redo_max_entries,
            retention,
            cleanup_roots,
        )?;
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

struct MeasuredSnapshotBytes {
    bytes: u64,
    exceeded: bool,
}

fn measure_operation_snapshot_bytes(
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

fn measure_snapshot_tree(
    path: &Path,
    remaining_bytes: u64,
) -> Result<MeasuredSnapshotBytes, UndoError> {
    if !path.exists() {
        return Ok(MeasuredSnapshotBytes {
            bytes: 0,
            exceeded: false,
        });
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

fn load_and_apply_redo_retention_journal_if_present(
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

fn drain_cleanup_roots_with_journal(
    history_path: &Path,
    snapshot_root: &Path,
    mut journal: RedoRetentionJournal,
) -> Result<(), UndoError> {
    let journal_path = redo_retention_journal_path(history_path);
    let rebased = rebase_cleanup_roots(snapshot_root, std::mem::take(&mut journal.cleanup_roots))?;
    let validated = validate_cleanup_roots(snapshot_root, &rebased)?;
    let mut remaining = Vec::new();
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
            Ok(_) => Err(UndoError::SnapshotCleanupIo {
                path: cleanup_root.clone(),
                operation: "remove",
                source: io::Error::new(
                    io::ErrorKind::NotADirectory,
                    "cleanup root is not a directory",
                ),
            }),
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
        }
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

fn recover_redo_retention_if_present(history_path: &Path) -> Result<Vec<PathBuf>, UndoError> {
    match recover_redo_retaining_stashes(history_path) {
        Ok(cleanup_roots) => Ok(cleanup_roots),
        Err(UndoError::MissingRedoRetentionJournal { .. }) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn persist_redo_retaining_stashes_journal_at_path(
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

fn persist_redo_retaining_stashes_at_path(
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

fn discard_redo_retaining_stashes_and_cleanup_with_lock_options(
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

fn rebase_cleanup_roots(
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

fn validate_cleanup_roots(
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
    let snapshot_root = snapshot_root.as_ref();
    let validated_roots = validate_cleanup_roots(snapshot_root, cleanup_roots)?;

    for cleanup_root in &validated_roots {
        match fs::symlink_metadata(cleanup_root) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(UndoError::SnapshotCleanupIo {
                    path: cleanup_root.clone(),
                    operation: "remove",
                    source: io::Error::new(
                        io::ErrorKind::NotADirectory,
                        "cleanup root is not a directory",
                    ),
                });
            }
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

    for cleanup_root in validated_roots {
        match fs::remove_dir_all(&cleanup_root) {
            Ok(()) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(UndoError::SnapshotCleanupIo {
                    path: cleanup_root,
                    operation: "remove",
                    source,
                });
            }
        }
    }
    Ok(())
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

fn reclaim_undo_hygiene_with_lock_options(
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

struct UndoHygieneInspection {
    scan: UndoHygieneScan,
    candidates: Vec<UndoHygieneCandidate>,
}

struct UndoHygieneCandidate {
    path: PathBuf,
    kind: HygieneCandidateKind,
}

enum HygieneCandidateKind {
    SnapshotDir,
    TempFile,
}

fn inspect_undo_hygiene(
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
            if !entry
                .file_type()
                .map_err(|source| UndoError::HygieneIo {
                    path: entry.path(),
                    operation: "inspect",
                    source,
                })?
                .is_dir()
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

fn add_reachable_snapshot_reference(reachable: &mut HashSet<String>, snapshot: &UndoSnapshotRef) {
    for reference in [&snapshot.file, &snapshot.rel] {
        if let Some(name) = reference.rsplit(['/', '\\']).next() {
            if !name.is_empty() {
                reachable.insert(name.to_owned());
            }
        }
    }
}

fn snapshot_created_at_ms(path: &Path) -> Result<u128, UndoError> {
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

fn parse_timestamp_ms(value: &str) -> Option<u128> {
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

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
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

fn history_temp_created_at_ms(name: &str) -> Option<u128> {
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

fn remove_hygiene_file(path: &Path) -> Result<u64, UndoError> {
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

fn remove_hygiene_tree_and_count(path: &Path) -> Result<u64, UndoError> {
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

fn hygiene_validation(path: &Path, reason: &str) -> UndoError {
    UndoError::Validation {
        path: path.to_path_buf(),
        field: "undoHygiene",
        reason: reason.to_owned(),
    }
}

fn register_stash_identity(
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

fn add_cleanup_root(
    cleanup_roots: &mut Vec<PathBuf>,
    cleanup_paths: &mut HashSet<PathBuf>,
    path: PathBuf,
) {
    if cleanup_paths.insert(path.clone()) {
        cleanup_roots.push(path);
    }
}

fn history_top<'a>(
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

fn direction_name(direction: HistoryDirection) -> &'static str {
    match direction {
        HistoryDirection::Undo => "undo",
        HistoryDirection::Redo => "redo",
    }
}

pub fn snapshot_manifest_path(snapshot: impl AsRef<Path>) -> PathBuf {
    let snapshot = snapshot.as_ref();
    if snapshot
        .file_name()
        .is_some_and(|name| name == "manifest.json")
    {
        snapshot.to_path_buf()
    } else {
        snapshot.join("manifest.json")
    }
}

pub fn read_snapshot_manifest(snapshot: impl AsRef<Path>) -> Result<SnapshotManifest, UndoError> {
    let (mut manifest, counts) = read_snapshot_manifest_metadata(snapshot.as_ref())?;
    let path = snapshot_manifest_path(snapshot);
    let root = path.parent().ok_or_else(|| {
        validation(
            &path,
            "snapshot",
            "manifest needs a parent directory".to_owned(),
        )
    })?;
    manifest.workspace_files = snapshot_payload_references(root, "workspace")?;
    manifest.worktree_files = snapshot_payload_references(root, "worktree")?;
    validate_snapshot_count(
        &path,
        "workspaceFiles",
        counts.workspace_files,
        manifest.workspace_files.len(),
    )?;
    validate_snapshot_count(
        &path,
        "worktreeFiles",
        counts.worktree_files,
        manifest.worktree_files.len(),
    )?;
    let sidequests_path = root.join("sidequests.json");
    let (sidequests, existed) = sidecar::read_json_strict(&sidequests_path, Value::Null)?;
    let actual_sidequests = if existed {
        manifest.sidequests = vec![snapshot_payload_reference(root, &sidequests_path)?];
        snapshot_sidequest_count(&sidequests_path, &sidequests)?
    } else {
        0
    };
    validate_snapshot_count(&path, "sidequests", counts.sidequests, actual_sidequests)?;
    Ok(manifest)
}

fn read_snapshot_manifest_metadata(
    snapshot: impl AsRef<Path>,
) -> Result<(SnapshotManifest, SnapshotFileCounts), UndoError> {
    let path = snapshot_manifest_path(snapshot);
    let (mut value, existed) = sidecar::read_json_strict(&path, Value::Null)?;
    if !existed {
        return Err(UndoError::MissingSnapshotManifest { path });
    }
    if value.get("workspaceFiles").is_some_and(Value::is_array)
        || value.get("worktreeFiles").is_some_and(Value::is_array)
        || value.get("sidequests").is_some_and(Value::is_array)
    {
        return Err(validation(
            &path,
            "workspaceFiles",
            "legacy array-format undo snapshot manifest is unsupported; run `sd doctor fix` to migrate"
                .to_owned(),
        ));
    }
    let counts = sidecar::parse_json_value::<SnapshotFileCounts>(&path, &value)?;
    for field in ["workspaceFiles", "worktreeFiles", "sidequests"] {
        value[field] = Value::Array(Vec::new());
    }
    let manifest = sidecar::parse_json_value(&path, &value)?;
    validate_manifest(&path, &manifest)?;
    Ok((manifest, counts))
}

pub(crate) fn inspect_legacy_undo_snapshot_manifests(
    paths: &crate::workspace_paths::WorkspacePaths,
) -> Result<Vec<PathBuf>, UndoError> {
    let snapshots_root = paths.journal_undo_snapshots_root();
    let entries = match fs::read_dir(&snapshots_root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(SidecarError::Read {
                path: snapshots_root,
                source,
            }
            .into())
        }
    };
    let mut legacy = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let manifest_path = entry.path().join("manifest.json");
        let (value, existed) = sidecar::read_json_strict(&manifest_path, Value::Null)?;
        if !existed {
            continue;
        }
        if value.get("workspaceFiles").is_some_and(Value::is_array)
            || value.get("worktreeFiles").is_some_and(Value::is_array)
            || value.get("sidequests").is_some_and(Value::is_array)
        {
            let manifest: SnapshotManifest = sidecar::parse_json_value(&manifest_path, &value)?;
            validate_manifest(&manifest_path, &manifest)?;
            legacy.push(manifest_path);
        }
    }
    legacy.sort();
    Ok(legacy)
}

pub(crate) fn migrate_legacy_undo_snapshot_manifests_for_doctor(
    paths: &crate::workspace_paths::WorkspacePaths,
) -> Result<Vec<PathBuf>, UndoError> {
    let legacy = inspect_legacy_undo_snapshot_manifests(paths)?;
    for manifest_path in &legacy {
        let (value, existed) = sidecar::read_json_strict(manifest_path, Value::Null)?;
        if !existed {
            continue;
        }
        let manifest: SnapshotManifest = sidecar::parse_json_value(manifest_path, &value)?;
        validate_manifest(manifest_path, &manifest)?;
        let snapshot_dir = manifest_path.parent().ok_or_else(|| {
            validation(
                manifest_path,
                "snapshot",
                "manifest needs a parent directory".to_owned(),
            )
        })?;
        write_snapshot_manifest(snapshot_dir, &manifest)?;
    }
    Ok(legacy)
}

fn snapshot_payload_references(
    root: &Path,
    group: &str,
) -> Result<Vec<UndoSnapshotRef>, UndoError> {
    fn collect(
        root: &Path,
        directory: &Path,
        references: &mut Vec<UndoSnapshotRef>,
    ) -> Result<(), UndoError> {
        let kind = match fs::symlink_metadata(directory) {
            Ok(metadata) => metadata.file_type(),
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(SidecarError::Read {
                    path: directory.to_path_buf(),
                    source,
                }
                .into())
            }
        };
        if !kind.is_dir() {
            return Err(validation(
                directory,
                "snapshotFile",
                "snapshot payload group must be a directory".to_owned(),
            ));
        }
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(SidecarError::Read {
                    path: directory.to_path_buf(),
                    source,
                }
                .into())
            }
        };
        for entry in entries {
            let entry = entry.map_err(|source| SidecarError::Read {
                path: directory.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|source| SidecarError::Read {
                path: path.clone(),
                source,
            })?;
            if kind.is_dir() {
                collect(root, &path, references)?;
            } else if kind.is_file() {
                references.push(snapshot_payload_reference(root, &path)?);
            } else {
                return Err(validation(
                    &path,
                    "snapshotFile",
                    "snapshot payload must be a regular file".to_owned(),
                ));
            }
        }
        Ok(())
    }
    let mut references = Vec::new();
    collect(root, &root.join(group), &mut references)?;
    references.sort_by(|left, right| left.rel.cmp(&right.rel));
    Ok(references)
}

fn snapshot_payload_reference(root: &Path, path: &Path) -> Result<UndoSnapshotRef, UndoError> {
    let kind = fs::symlink_metadata(path)
        .map_err(|source| SidecarError::Read {
            path: path.to_path_buf(),
            source,
        })?
        .file_type();
    if !kind.is_file() {
        return Err(validation(
            path,
            "snapshotFile",
            "snapshot payload must be a regular file".to_owned(),
        ));
    }
    let relative = path.strip_prefix(root).map_err(|_| {
        validation(
            path,
            "snapshotFile",
            "payload must be inside the snapshot".to_owned(),
        )
    })?;
    let relative = relative
        .to_str()
        .ok_or_else(|| {
            validation(
                path,
                "snapshotFile",
                "payload path must be UTF-8".to_owned(),
            )
        })?
        .replace('\\', "/");
    validate_archive_path(&relative)
        .map_err(|error| validation(path, "snapshotFile", error.to_string()))?;
    let bytes = fs::read(path).map_err(|source| SidecarError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let bytes = if relative == "workspace/streams.json" {
        crate::snapshot::canonical_json_bytes(&bytes)
    } else {
        bytes
    };
    Ok(UndoSnapshotRef {
        file: root.to_string_lossy().into_owned(),
        state_hash: hash_snapshot_entries([SnapshotHashEntry::new(relative.clone(), bytes)], None),
        rel: relative,
    })
}

fn snapshot_sidequest_count(path: &Path, value: &Value) -> Result<usize, UndoError> {
    value
        .get("sidequests")
        .and_then(Value::as_object)
        .map(|entries| entries.len())
        .ok_or_else(|| {
            validation(
                path,
                "sidequests",
                "snapshot sidequests must contain an object".to_owned(),
            )
        })
}

fn validate_snapshot_count(
    path: &Path,
    field: &'static str,
    expected: usize,
    actual: usize,
) -> Result<(), UndoError> {
    if actual != expected {
        return Err(validation(
            path,
            field,
            format!("snapshot records {expected} entries but contains {actual}"),
        ));
    }
    Ok(())
}

pub fn write_snapshot_manifest(
    snapshot: impl AsRef<Path>,
    manifest: &SnapshotManifest,
) -> Result<(), UndoError> {
    let path = snapshot_manifest_path(snapshot);
    validate_manifest(&path, manifest)?;
    let sidequests = if manifest.sidequests.is_empty() {
        0
    } else {
        let sidequests_path = path
            .parent()
            .ok_or_else(|| {
                validation(
                    &path,
                    "snapshot",
                    "manifest needs a parent directory".to_owned(),
                )
            })?
            .join("sidequests.json");
        let (value, existed) = sidecar::read_json_strict(&sidequests_path, Value::Null)?;
        if !existed {
            return Err(validation(
                &sidequests_path,
                "sidequests",
                "snapshot sidequest payload is missing".to_owned(),
            ));
        }
        snapshot_sidequest_count(&sidequests_path, &value)?
    };
    let mut value = serde_json::to_value(manifest).map_err(|source| SidecarError::Write {
        path: path.clone(),
        source: Box::new(source),
    })?;
    value["workspaceFiles"] = Value::from(manifest.workspace_files.len());
    value["worktreeFiles"] = Value::from(manifest.worktree_files.len());
    value["sidequests"] = Value::from(sidequests);
    sidecar::write_json_atomic(&path, &value)?;
    Ok(())
}

fn validate_history(path: &Path, history: &UndoHistory) -> Result<(), UndoError> {
    validate_version(path, history.version, UNDO_VERSION)?;
    for operation in history.undo.iter().chain(history.redo.iter()) {
        validate_operation(path, operation)?;
    }
    if let Some(stashes) = &history.stashes {
        for stash in stashes {
            validate_stash(path, stash)?;
        }
    }
    Ok(())
}

fn validate_operation(path: &Path, operation: &UndoOperation) -> Result<(), UndoError> {
    validate_non_empty(path, "eventId", &operation.event_id)?;
    validate_non_empty(path, "command", &operation.command)?;
    validate_non_empty(path, "worktree", &operation.worktree)?;
    validate_non_empty(path, "recordedAt", &operation.recorded_at)?;
    validate_snapshot_ref(path, "before", &operation.before)?;
    validate_snapshot_ref(path, "after", &operation.after)?;
    if let Some(stash) = &operation.stash {
        validate_snapshot_ref(path, "stash", stash)?;
    }
    Ok(())
}

fn validate_stash(path: &Path, stash: &UndoStashEntry) -> Result<(), UndoError> {
    validate_non_empty(path, "eventId", &stash.event_id)?;
    validate_non_empty(path, "command", &stash.command)?;
    validate_non_empty(path, "recordedAt", &stash.recorded_at)?;
    validate_non_empty(path, "discardedAt", &stash.discarded_at)?;
    validate_snapshot_ref(path, "stash", &stash.stash)
}

fn validate_manifest(path: &Path, manifest: &SnapshotManifest) -> Result<(), UndoError> {
    validate_version(path, manifest.version, SNAPSHOT_VERSION)?;
    if manifest.kind != SNAPSHOT_KIND {
        return Err(validation(
            path,
            "kind",
            format!("expected {SNAPSHOT_KIND:?}, found {:?}", manifest.kind),
        ));
    }
    validate_non_empty(path, "createdAt", &manifest.created_at)?;
    validate_non_empty(path, "repoRoot", &manifest.repo_root)?;
    validate_non_empty(path, "worktree", &manifest.worktree)?;
    validate_non_empty(path, "stateHash", &manifest.state_hash)?;
    if let Some(head) = &manifest.head {
        validate_non_empty(path, "head", head)?;
    }
    if let Some(ref_name) = &manifest.ref_name {
        validate_non_empty(path, "ref", ref_name)?;
    }
    for snapshot_ref in manifest
        .workspace_files
        .iter()
        .chain(manifest.worktree_files.iter())
        .chain(manifest.sidequests.iter())
    {
        validate_snapshot_ref(path, "snapshotFile", snapshot_ref)?;
    }
    for deleted_path in &manifest.deleted_worktree_files {
        validate_deleted_worktree_path(path, deleted_path)?;
    }
    Ok(())
}

fn validate_deleted_worktree_path(path: &Path, relative: &str) -> Result<(), UndoError> {
    if relative.is_empty() || relative.contains('\0') {
        return Err(validation(
            path,
            "deletedWorktreeFile",
            "path must be a safe relative path".to_owned(),
        ));
    }
    let relative_path = Path::new(relative);
    if relative == "."
        || relative_path.is_absolute()
        || relative_path.components().any(|component| {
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
            path,
            "deletedWorktreeFile",
            "path must be a safe relative path".to_owned(),
        ));
    }
    Ok(())
}

fn validate_snapshot_ref(
    path: &Path,
    field: &'static str,
    snapshot_ref: &UndoSnapshotRef,
) -> Result<(), UndoError> {
    validate_non_empty(path, field, &snapshot_ref.file)?;
    validate_non_empty(path, field, &snapshot_ref.rel)?;
    validate_non_empty(path, field, &snapshot_ref.state_hash)?;
    let rel_path = Path::new(&snapshot_ref.rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
        || rel_path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(validation(
            path,
            field,
            "rel must be a safe relative path".to_owned(),
        ));
    }
    Ok(())
}

fn validate_version(path: &Path, found: u32, expected: u32) -> Result<(), UndoError> {
    if found == expected {
        Ok(())
    } else {
        Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected,
            found,
        }
        .into())
    }
}

fn validate_non_empty(path: &Path, field: &'static str, value: &str) -> Result<(), UndoError> {
    if value.is_empty() {
        Err(validation(
            path,
            field,
            "value must not be empty".to_owned(),
        ))
    } else {
        Ok(())
    }
}

fn validation(path: &Path, field: &'static str, reason: String) -> UndoError {
    UndoError::Validation {
        path: path.to_path_buf(),
        field,
        reason,
    }
}

fn empty_history_restore_journal() -> HistoryRestoreJournal {
    HistoryRestoreJournal {
        version: HISTORY_RESTORE_JOURNAL_VERSION,
        direction: HistoryDirection::Undo,
        event_id: String::new(),
        history_path: String::new(),
        snapshot_dir: String::new(),
        phase: HistoryRestoreJournalPhase::Prepared,
        history_before: UndoHistory::default(),
        history_after: UndoHistory::default(),
    }
}

fn empty_redo_retention_journal() -> RedoRetentionJournal {
    RedoRetentionJournal {
        version: REDO_RETENTION_JOURNAL_VERSION,
        history_path: String::new(),
        phase: RedoRetentionJournalPhase::Prepared,
        history_before: UndoHistory::default(),
        history_after: UndoHistory::default(),
        cleanup_roots: Vec::new(),
    }
}

fn validate_history_restore_journal(
    path: &Path,
    journal: &HistoryRestoreJournal,
) -> Result<(), UndoError> {
    validate_version(path, journal.version, HISTORY_RESTORE_JOURNAL_VERSION)?;
    validate_non_empty(path, "eventId", &journal.event_id)?;
    validate_non_empty(path, "historyPath", &journal.history_path)?;
    validate_non_empty(path, "snapshotDir", &journal.snapshot_dir)?;
    validate_history(path, &journal.history_before)?;
    validate_history(path, &journal.history_after)?;
    Ok(())
}

fn validate_redo_retention_journal(
    path: &Path,
    journal: &RedoRetentionJournal,
) -> Result<(), UndoError> {
    validate_version(path, journal.version, REDO_RETENTION_JOURNAL_VERSION)?;
    validate_non_empty(path, "historyPath", &journal.history_path)?;
    validate_history(path, &journal.history_before)?;
    validate_history(path, &journal.history_after)?;
    for cleanup_root in &journal.cleanup_roots {
        let cleanup_root = cleanup_root.to_str().ok_or_else(|| {
            validation(path, "cleanupRoot", "path must be valid UTF-8".to_owned())
        })?;
        validate_non_empty(path, "cleanupRoot", cleanup_root)?;
        if cleanup_root.contains('\0') {
            return Err(validation(
                path,
                "cleanupRoot",
                "path must not contain NUL".to_owned(),
            ));
        }
    }
    Ok(())
}

fn remove_history_restore_journal(path: &Path) -> Result<(), UndoError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UndoError::JournalIo {
            path: path.to_path_buf(),
            operation: "remove",
            source,
        }),
    }
}

fn remove_redo_retention_journal(path: &Path) -> Result<(), UndoError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UndoError::RedoRetentionJournalIo {
            path: path.to_path_buf(),
            operation: "remove",
            source,
        }),
    }
}

fn unsafe_event_id(event_id: &str, reason: &str) -> UndoError {
    UndoError::UnsafeEventId {
        event_id: event_id.to_owned(),
        reason: reason.to_owned(),
    }
}

fn archive_path_error(rel: &str, reason: &str) -> UndoError {
    validation(Path::new(rel), "archivePath", reason.to_owned())
}

fn entry_hash_bytes(entry: &SnapshotHashEntry) -> Vec<u8> {
    if entry.name.starts_with("workspace/") && entry.name.ends_with(".json") {
        if let Ok(value) = serde_json::from_slice::<Value>(&entry.bytes) {
            let mut canonical = String::new();
            append_canonical_json(&value, &mut canonical);
            return canonical.into_bytes();
        }
    }
    entry.bytes.clone()
}

pub(crate) fn append_canonical_json(value: &Value, output: &mut String) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => {
            output.push_str(&serialize_json_string(value));
        }
        Value::String(value) => {
            output.push_str(&serialize_json_string(value));
        }
        Value::Array(values) => {
            output.push('[');
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                append_canonical_json(value, output);
            }
            output.push(']');
        }
        Value::Object(values) => {
            let mut fields: Vec<_> = values
                .iter()
                .filter(|(key, _)| *key != "createdAt" && *key != "updatedAt")
                .collect();
            fields.sort_by_key(|(key, _)| *key);
            output.push('{');
            for (index, (key, value)) in fields.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(&serialize_json_string(key));
                output.push(':');
                append_canonical_json(value, output);
            }
            output.push('}');
        }
    }
}

fn serialize_json_string<T: Serialize>(value: &T) -> String {
    match serde_json::to_string(value) {
        Ok(serialized) => serialized,
        Err(error) => panic!("serializing an in-memory JSON value failed: {error}"),
    }
}

fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = digest.as_ref();
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_root(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from("target")
            .join("undo-tests")
            .join(format!("{name}-{counter}"));
        fs::create_dir_all(&root).required("test root");
        root
    }

    fn snapshot_ref() -> UndoSnapshotRef {
        UndoSnapshotRef {
            file: "/repo/file.txt".to_owned(),
            rel: "file.txt".to_owned(),
            state_hash: "hash".to_owned(),
        }
    }

    fn snapshot_ref_at(file: &str, rel: &str, state_hash: &str) -> UndoSnapshotRef {
        UndoSnapshotRef {
            file: file.to_owned(),
            rel: rel.to_owned(),
            state_hash: state_hash.to_owned(),
        }
    }

    fn operation() -> UndoOperation {
        UndoOperation {
            event_id: "event-1".to_owned(),
            command: "edit".to_owned(),
            argv: vec!["file.txt".to_owned()],
            worktree: "default".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-01-02T03:04:05Z".to_owned(),
            before: snapshot_ref(),
            after: snapshot_ref(),
            worktree_extra: Some(serde_json::json!({"mode": "normal"})),
            extra: BTreeMap::new(),
            stash: None,
        }
    }

    fn operation_with_event(event_id: &str, before: &Path, after: &Path) -> UndoOperation {
        let mut operation = operation();
        operation.event_id = event_id.to_owned();
        operation.before = snapshot_ref_at(
            &before.to_string_lossy(),
            &format!("{event_id}-before"),
            "before",
        );
        operation.after = snapshot_ref_at(
            &after.to_string_lossy(),
            &format!("{event_id}-after"),
            "after",
        );
        operation
    }

    fn manifest() -> SnapshotManifest {
        SnapshotManifest {
            version: SNAPSHOT_VERSION,
            kind: SNAPSHOT_KIND.to_owned(),
            created_at: "2026-01-02T03:04:05Z".to_owned(),
            repo_root: "/repo".to_owned(),
            worktree: "default".to_owned(),
            head: Some("head".to_owned()),
            ref_name: Some("refs/heads/main".to_owned()),
            state_hash: "state".to_owned(),
            workspace_files: Vec::new(),
            worktree_files: Vec::new(),
            deleted_worktree_files: Vec::new(),
            sidequests: Vec::new(),
        }
    }

    #[test]
    fn history_round_trip_uses_camel_case_and_preserves_optional_fields() {
        let history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation()],
            redo: Vec::new(),
            stashes: None,
        };
        let json = serde_json::to_string(&history).required("serialize history");
        assert!(json.contains("\"eventId\""));
        assert!(json.contains("\"recordedAt\""));
        assert!(json.contains("\"worktreeExtra\""));
        assert_eq!(
            serde_json::from_str::<UndoHistory>(&json).required("parse history"),
            history
        );
    }

    #[test]
    fn undo_retention_reads_positive_workspace_config_values() {
        let root = test_root("undo-retention-config");
        fs::write(
            root.join("config.json"),
            br#"{"journal":{"undo":{"maxEntries":"2","maxBytes":"10","minEntries":"1"}}}"#,
        )
        .required("write retention config");

        assert_eq!(
            read_undo_retention(&root).required("read retention config"),
            UndoRetention {
                max_entries: 2,
                max_bytes: 10,
                min_entries: 1,
            }
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_retention_evicts_oldest_by_count_and_bytes_but_preserves_minimum() {
        let root = test_root("undo-retention");
        let snapshot_root = root.join("snapshots");
        let mut operations = Vec::new();
        for (event_id, size) in [("event-1", 1), ("event-2", 4), ("event-3", 4)] {
            let before = snapshot_root.join(format!("{event_id}-before"));
            let after = snapshot_root.join(format!("{event_id}-after"));
            fs::create_dir_all(&before).required("create before snapshot");
            fs::create_dir_all(&after).required("create after snapshot");
            fs::write(before.join("payload"), vec![b'x'; size]).required("write before payload");
            fs::write(after.join("payload"), vec![b'y'; size]).required("write after payload");
            operations.push(operation_with_event(event_id, &before, &after));
        }
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: operations,
            redo: Vec::new(),
            stashes: None,
        };

        let evicted = evict_undo_history(
            &mut history,
            UndoRetention {
                max_entries: 2,
                max_bytes: 10,
                min_entries: 2,
            },
        )
        .required("evict undo history");

        assert_eq!(
            evicted
                .iter()
                .map(|operation| operation.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["event-1"]
        );
        assert_eq!(
            history
                .undo
                .iter()
                .map(|operation| operation.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["event-2", "event-3"]
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_preserves_stash_metadata_clears_redo_and_leaves_undo_unchanged() {
        let mut undo_operation = operation();
        undo_operation.event_id = "undo-event".to_owned();
        let mut redo_operation = operation();
        redo_operation.event_id = "redo-event".to_owned();
        redo_operation.stash = Some(snapshot_ref_at(
            "/repo/snapshots/redo-stash",
            "snapshots/redo-stash",
            "drift-hash",
        ));
        let expected_undo = vec![undo_operation.clone()];
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: expected_undo.clone(),
            redo: vec![redo_operation.clone()],
            stashes: None,
        };

        let cleanup = discard_redo_retaining_stashes(&mut history, "2026-02-03T04:05:06Z", 1)
            .required("retain redo stash");

        assert!(cleanup.is_empty());
        assert_eq!(history.undo, expected_undo);
        assert!(history.redo.is_empty());
        assert_eq!(
            history.stashes,
            Some(vec![UndoStashEntry {
                event_id: redo_operation.event_id,
                command: redo_operation.command,
                recorded_at: redo_operation.recorded_at,
                discarded_at: "2026-02-03T04:05:06Z".to_owned(),
                stash: redo_operation.stash.required("stash"),
            }])
        );
    }

    #[test]
    fn redo_retention_evicts_oldest_stashes_in_stable_order() {
        let old = UndoStashEntry {
            event_id: "old-event".to_owned(),
            command: "old".to_owned(),
            recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            discarded_at: "2026-01-02T00:00:00Z".to_owned(),
            stash: snapshot_ref_at("/repo/snapshots/old", "snapshots/old", "old"),
        };
        let middle = UndoStashEntry {
            event_id: "middle-event".to_owned(),
            command: "middle".to_owned(),
            recorded_at: "2026-01-03T00:00:00Z".to_owned(),
            discarded_at: "2026-01-04T00:00:00Z".to_owned(),
            stash: snapshot_ref_at("/repo/snapshots/middle", "snapshots/middle", "middle"),
        };
        let mut redo_operation = operation();
        redo_operation.event_id = "new-event".to_owned();
        redo_operation.stash = Some(snapshot_ref_at(
            "/repo/snapshots/new",
            "snapshots/new",
            "new",
        ));
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo_operation],
            stashes: Some(vec![old, middle.clone()]),
        };

        let cleanup = discard_redo_retaining_stashes(&mut history, "2026-01-05T00:00:00Z", 2)
            .required("evict oldest stash");

        assert_eq!(cleanup, vec![PathBuf::from("/repo/snapshots/old")]);
        assert_eq!(
            history
                .stashes
                .as_ref()
                .required("retained stashes")
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["middle-event", "new-event"]
        );
    }

    #[test]
    fn redo_retention_reports_deduplicated_unstashed_and_evicted_roots() {
        let mut first = operation();
        first.event_id = "first".to_owned();
        first.before = snapshot_ref_at("/repo/snapshots/before", "snapshots/before", "before");
        first.after = snapshot_ref_at("/repo/snapshots/shared", "snapshots/shared", "shared");
        let mut second = operation();
        second.event_id = "second".to_owned();
        second.before = snapshot_ref_at("/repo/snapshots/shared", "snapshots/shared", "shared");
        second.after = snapshot_ref_at("/repo/snapshots/after", "snapshots/after", "after");
        let mut stashed = operation();
        stashed.event_id = "stashed".to_owned();
        stashed.stash = Some(snapshot_ref_at(
            "/repo/snapshots/stash",
            "snapshots/stash",
            "stash",
        ));
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![first, second, stashed],
            stashes: None,
        };

        let cleanup = discard_redo_retaining_stashes(&mut history, "2026-01-05T00:00:00Z", 0)
            .required("report cleanup roots");

        assert_eq!(
            cleanup,
            vec![
                PathBuf::from("/repo/snapshots/before"),
                PathBuf::from("/repo/snapshots/shared"),
                PathBuf::from("/repo/snapshots/after"),
                PathBuf::from("/repo/snapshots/stash"),
            ]
        );
        assert!(history.redo.is_empty());
        assert!(history.stashes.is_none());
    }

    #[test]
    fn redo_retention_zero_bound_discards_stashes_without_mutating_undo() {
        let mut undo_operation = operation();
        undo_operation.event_id = "undo-event".to_owned();
        let mut redo_operation = operation();
        redo_operation.event_id = "redo-event".to_owned();
        redo_operation.stash = Some(snapshot_ref_at(
            "/repo/snapshots/zero",
            "snapshots/zero",
            "zero",
        ));
        let expected_undo = vec![undo_operation.clone()];
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: expected_undo.clone(),
            redo: vec![redo_operation],
            stashes: None,
        };

        let cleanup = discard_redo_retaining_stashes(&mut history, "2026-01-06T00:00:00Z", 0)
            .required("discard zero retained stashes");

        assert_eq!(cleanup, vec![PathBuf::from("/repo/snapshots/zero")]);
        assert_eq!(history.undo, expected_undo);
        assert!(history.redo.is_empty());
        assert!(history.stashes.is_none());
    }

    #[test]
    fn redo_retention_persists_cleared_redo_retained_stashes_and_cleanup_roots() {
        let root = test_root("redo-retention-persists");
        let history_path = root.join("history.json");
        let before = root.join("snapshots/before");
        let shared = root.join("snapshots/shared");
        let after = root.join("snapshots/after");
        let stash = root.join("snapshots/stash");
        for path in [&before, &shared, &after, &stash] {
            fs::create_dir_all(path).required("create snapshot payload");
        }

        let mut undo_operation = operation();
        undo_operation.event_id = "undo-event".to_owned();
        let mut first = operation();
        first.event_id = "first".to_owned();
        first.before = snapshot_ref_at(&before.to_string_lossy(), "snapshots/before", "before");
        first.after = snapshot_ref_at(&shared.to_string_lossy(), "snapshots/shared", "shared");
        let mut second = operation();
        second.event_id = "second".to_owned();
        second.before = snapshot_ref_at(&shared.to_string_lossy(), "snapshots/shared", "shared");
        second.after = snapshot_ref_at(&after.to_string_lossy(), "snapshots/after", "after");
        let mut stashed = operation();
        stashed.event_id = "stashed".to_owned();
        stashed.stash = Some(snapshot_ref_at(
            &stash.to_string_lossy(),
            "snapshots/stash",
            "stash",
        ));
        let expected_undo = vec![undo_operation.clone()];
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: expected_undo.clone(),
                redo: vec![first, second, stashed.clone()],
                stashes: None,
            },
        )
        .required("write initial history");

        let cleanup =
            discard_redo_retaining_stashes_at_path(&history_path, "2026-02-03T04:05:06Z", 1)
                .required("persist redo retention");

        assert_eq!(cleanup, vec![before.clone(), shared.clone(), after.clone()]);
        let persisted = read_history(&history_path).required("read retained history");
        assert_eq!(persisted.undo, expected_undo);
        assert!(persisted.redo.is_empty());
        assert_eq!(
            persisted
                .stashes
                .as_ref()
                .required("retained stash")
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["stashed"]
        );
        assert_eq!(
            persisted.stashes.required("retained stash metadata"),
            vec![UndoStashEntry {
                event_id: stashed.event_id,
                command: stashed.command,
                recorded_at: stashed.recorded_at,
                discarded_at: "2026-02-03T04:05:06Z".to_owned(),
                stash: stashed.stash.required("stash"),
            }]
        );
        for path in [&before, &shared, &after, &stash] {
            assert!(path.exists(), "cleanup roots must not be deleted");
        }
        assert!(!redo_retention_journal_path(&history_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_recovers_prepared_journal_after_history_write_failure() {
        let root = test_root("redo-retention-recovery-prepared");
        let history_path = root.join("history.json");
        let before = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![operation()],
            stashes: None,
        };
        let mut after = before.clone();
        let cleanup_roots = discard_redo_retaining_stashes(&mut after, "2026-02-05T00:00:00Z", 0)
            .required("prepare retained history");
        write_history(&history_path, &before).required("write before history");
        write_redo_retention_journal(
            redo_retention_journal_path(&history_path),
            &RedoRetentionJournal {
                version: REDO_RETENTION_JOURNAL_VERSION,
                history_path: history_path.to_string_lossy().into_owned(),
                phase: RedoRetentionJournalPhase::Prepared,
                history_before: before,
                history_after: after.clone(),
                cleanup_roots: cleanup_roots.clone(),
            },
        )
        .required("write prepared journal");

        let recovered =
            recover_redo_retaining_stashes(&history_path).required("recover prepared journal");

        assert_eq!(recovered, cleanup_roots);
        assert_eq!(
            read_history(&history_path).required("read recovered history"),
            after
        );
        assert!(!redo_retention_journal_path(&history_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_recovery_accepts_already_applied_history_and_cleans_journal() {
        let root = test_root("redo-retention-recovery-applied");
        let history_path = root.join("history.json");
        let before = UndoHistory::default();
        let mut after = before.clone();
        let cleanup_roots = discard_redo_retaining_stashes(&mut after, "2026-02-06T00:00:00Z", 0)
            .required("prepare applied history");
        write_history(&history_path, &after).required("write applied history");
        write_redo_retention_journal(
            redo_retention_journal_path(&history_path),
            &RedoRetentionJournal {
                version: REDO_RETENTION_JOURNAL_VERSION,
                history_path: history_path.to_string_lossy().into_owned(),
                phase: RedoRetentionJournalPhase::HistoryApplied,
                history_before: before,
                history_after: after,
                cleanup_roots: cleanup_roots.clone(),
            },
        )
        .required("write applied journal");

        assert_eq!(
            recover_redo_retaining_stashes(&history_path).required("recover applied journal"),
            cleanup_roots
        );
        assert!(!redo_retention_journal_path(&history_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_recovery_rejects_unrelated_history_without_journal_cleanup() {
        let root = test_root("redo-retention-recovery-conflict");
        let history_path = root.join("history.json");
        let before = UndoHistory::default();
        let mut after = before.clone();
        let cleanup_roots = discard_redo_retaining_stashes(&mut after, "2026-02-07T00:00:00Z", 0)
            .required("prepare conflicting history");
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: vec![operation()],
                redo: Vec::new(),
                stashes: None,
            },
        )
        .required("write unrelated history");
        write_redo_retention_journal(
            redo_retention_journal_path(&history_path),
            &RedoRetentionJournal {
                version: REDO_RETENTION_JOURNAL_VERSION,
                history_path: history_path.to_string_lossy().into_owned(),
                phase: RedoRetentionJournalPhase::Prepared,
                history_before: before,
                history_after: after,
                cleanup_roots,
            },
        )
        .required("write conflicting journal");

        let error = recover_redo_retaining_stashes(&history_path)
            .expect_err("unrelated history must be rejected");

        assert!(matches!(
            error,
            UndoError::RedoRetentionRecoveryConflict { .. }
        ));
        assert!(redo_retention_journal_path(&history_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_cleanup_failure_is_reported_after_history_transition() {
        let root = test_root("redo-retention-cleanup-failure");
        let history_path = root.join("history.json");
        let snapshot_root = root.join("snapshots");
        let cleanup_file = snapshot_root.join("not-a-directory");
        fs::create_dir_all(&snapshot_root).required("create snapshot root");
        fs::write(&cleanup_file, b"payload").required("create cleanup failure");
        let mut redo = operation();
        redo.before = snapshot_ref_at(
            &cleanup_file.to_string_lossy(),
            "snapshots/not-a-directory",
            "before",
        );
        redo.after = snapshot_ref_at(
            &cleanup_file.to_string_lossy(),
            "snapshots/not-a-directory",
            "after",
        );
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: Vec::new(),
                redo: vec![redo],
                stashes: None,
            },
        )
        .required("write cleanup failure history");

        let error = discard_redo_retaining_stashes_and_cleanup_at_path(
            &history_path,
            &snapshot_root,
            "2026-02-08T00:00:00Z",
            0,
        )
        .expect_err("cleanup failure must be returned");

        assert!(matches!(error, UndoError::SnapshotCleanupIo { .. }));
        assert!(read_history(&history_path)
            .required("read transitioned history")
            .redo
            .is_empty());
        assert!(!redo_retention_journal_path(&history_path).exists());
        assert!(cleanup_file.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_lock_normal_path_releases_after_cleanup() {
        let root = test_root("redo-retention-lock-normal");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let before = snapshot_root.join("before");
        let after = snapshot_root.join("after");
        fs::create_dir_all(&before).required("create before snapshot");
        fs::create_dir_all(&after).required("create after snapshot");

        let mut redo = operation();
        redo.before = snapshot_ref_at(&before.to_string_lossy(), "before", "before");
        redo.after = snapshot_ref_at(&after.to_string_lossy(), "after", "after");
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: Vec::new(),
                redo: vec![redo],
                stashes: None,
            },
        )
        .required("write normal-path history");

        discard_redo_retaining_stashes_and_cleanup_with_lock_options(
            &history_path,
            &lock_dir,
            &snapshot_root,
            "2026-02-09T00:00:00Z",
            0,
            LockOptions::default().with_max_retries(0),
        )
        .required("run locked redo retention");

        assert!(read_history(&history_path)
            .required("read locked history")
            .redo
            .is_empty());
        assert!(!before.exists());
        assert!(!after.exists());
        assert!(!redo_retention_journal_path(&history_path).exists());
        assert!(!crate::locks::is_lock_held(
            &lock_dir,
            LockOptions::default().stale_after
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_lock_contention_does_not_mutate_history() {
        let root = test_root("redo-retention-lock-contention");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![operation()],
            stashes: None,
        };
        write_history(&history_path, &history).required("write contended history");
        let original_bytes = fs::read(&history_path).required("read original history");
        let mut held =
            LockGuard::acquire_with_options(&lock_dir, LockOptions::default().with_max_retries(0))
                .required("hold lock");

        let error = discard_redo_retaining_stashes_and_cleanup_with_lock_options(
            &history_path,
            &lock_dir,
            &snapshot_root,
            "2026-02-10T00:00:00Z",
            0,
            LockOptions::default().with_max_retries(0),
        )
        .expect_err("contention must prevent the transaction");

        assert!(matches!(
            error,
            RedoRetentionTransactionError::Acquire(LockError::Contended { .. })
        ));
        assert_eq!(
            fs::read(&history_path).required("read unchanged history"),
            original_bytes
        );
        assert!(!redo_retention_journal_path(&history_path).exists());
        held.release().required("release held lock");
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_lock_cleanup_failure_releases_after_durable_transition() {
        let root = test_root("redo-retention-lock-cleanup-failure");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let cleanup_file = snapshot_root.join("not-a-directory");
        fs::create_dir_all(&snapshot_root).required("create snapshot root");
        fs::write(&cleanup_file, b"payload").required("create cleanup failure");
        let mut redo = operation();
        redo.before = snapshot_ref_at(&cleanup_file.to_string_lossy(), "not-a-directory", "before");
        redo.after = snapshot_ref_at(&cleanup_file.to_string_lossy(), "not-a-directory", "after");
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: Vec::new(),
                redo: vec![redo],
                stashes: None,
            },
        )
        .required("write cleanup failure history");

        let error = discard_redo_retaining_stashes_and_cleanup_with_lock_options(
            &history_path,
            &lock_dir,
            &snapshot_root,
            "2026-02-11T00:00:00Z",
            0,
            LockOptions::default().with_max_retries(0),
        )
        .required_err("cleanup failure must be returned");

        assert!(matches!(
            error,
            RedoRetentionTransactionError::Operation(error)
                if matches!(error.as_ref(), UndoError::SnapshotCleanupIo { .. })
        ));
        assert!(read_history(&history_path)
            .required("read durably transitioned history")
            .redo
            .is_empty());
        // Failed cleanup roots remain durably queued in the journal for idempotent retry
        // while the writer lock is released after the durable history transition.
        let pending_journal =
            read_redo_retention_journal(redo_retention_journal_path(&history_path))
                .required("read queued cleanup journal");
        assert_eq!(
            pending_journal.phase,
            RedoRetentionJournalPhase::HistoryApplied
        );
        assert_eq!(pending_journal.cleanup_roots, vec![cleanup_file.clone()]);
        assert!(cleanup_file.exists());
        assert!(!crate::locks::is_lock_held(
            &lock_dir,
            LockOptions::default().stale_after
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn mutation_history_path_clears_redo_retains_stashes_and_cleans_after_history_commit() {
        let root = test_root("mutation-history-path");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let redo_before = snapshot_root.join("redo-before");
        let redo_after = snapshot_root.join("redo-after");
        let old_stash = snapshot_root.join("old-stash");
        let retained_stash = snapshot_root.join("retained-stash");
        let new_before = snapshot_root.join("new-before");
        let new_after = snapshot_root.join("new-after");
        for directory in [
            &redo_before,
            &redo_after,
            &old_stash,
            &retained_stash,
            &new_before,
            &new_after,
        ] {
            fs::create_dir_all(directory).required("create mutation snapshot");
        }

        let existing_stash = UndoStashEntry {
            event_id: "old-stash-event".to_owned(),
            command: "edit".to_owned(),
            recorded_at: "2026-09-11T00:00:00Z".to_owned(),
            discarded_at: "2026-09-11T00:01:00Z".to_owned(),
            stash: snapshot_ref_at(
                &old_stash.to_string_lossy(),
                "snapshots/old-stash",
                "old-stash",
            ),
        };
        let mut redo_without_stash = operation();
        redo_without_stash.event_id = "redo-without-stash".to_owned();
        redo_without_stash.before = snapshot_ref_at(
            &redo_before.to_string_lossy(),
            "snapshots/redo-before",
            "redo-before",
        );
        redo_without_stash.after = snapshot_ref_at(
            &redo_after.to_string_lossy(),
            "snapshots/redo-after",
            "redo-after",
        );
        let mut redo_with_stash = operation();
        redo_with_stash.event_id = "redo-with-stash".to_owned();
        redo_with_stash.stash = Some(snapshot_ref_at(
            &retained_stash.to_string_lossy(),
            "snapshots/retained-stash",
            "retained-stash",
        ));
        let new_operation = UndoOperation {
            event_id: "new-mutation".to_owned(),
            command: "submit".to_owned(),
            argv: vec!["file.txt".to_owned()],
            worktree: "default".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-09-11T00:02:00Z".to_owned(),
            before: snapshot_ref_at(
                &new_before.to_string_lossy(),
                "snapshots/new-before",
                "new-before",
            ),
            after: snapshot_ref_at(
                &new_after.to_string_lossy(),
                "snapshots/new-after",
                "new-after",
            ),
            worktree_extra: None,
            extra: BTreeMap::new(),
            stash: None,
        };
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: Vec::new(),
                redo: vec![redo_without_stash, redo_with_stash],
                stashes: Some(vec![existing_stash]),
            },
        )
        .required("write mutation history");

        record_successful_mutation_with_lock(
            &history_path,
            &lock_dir,
            &snapshot_root,
            new_operation.clone(),
            "2026-09-11T00:03:00Z",
            1,
        )
        .required("record successful mutation");

        let history = read_history(&history_path).required("read mutation history");
        assert_eq!(history.redo, Vec::new());
        assert_eq!(
            history
                .undo
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["new-mutation"]
        );
        assert_eq!(
            history
                .stashes
                .required("retained mutation stash")
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["redo-with-stash"]
        );
        assert_eq!(history.undo[0], new_operation);
        assert!(!redo_before.exists());
        assert!(!redo_after.exists());
        assert!(!old_stash.exists());
        assert!(retained_stash.exists());
        assert!(new_before.exists());
        assert!(new_after.exists());
        assert!(!redo_retention_journal_path(&history_path).exists());
        assert!(!crate::locks::is_lock_held(
            &lock_dir,
            LockOptions::default().stale_after
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn mutation_history_path_recovers_interrupted_retention_before_recording_new_operation() {
        let root = test_root("mutation-history-recovery");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let interrupted_before = snapshot_root.join("interrupted-before");
        let interrupted_after = snapshot_root.join("interrupted-after");
        let new_before = snapshot_root.join("new-before");
        let new_after = snapshot_root.join("new-after");
        for directory in [
            &interrupted_before,
            &interrupted_after,
            &new_before,
            &new_after,
        ] {
            fs::create_dir_all(directory).required("create recovery snapshot");
        }

        let mut redo = operation();
        redo.event_id = "interrupted-redo".to_owned();
        redo.before = snapshot_ref_at(
            &interrupted_before.to_string_lossy(),
            "snapshots/interrupted-before",
            "interrupted-before",
        );
        redo.after = snapshot_ref_at(
            &interrupted_after.to_string_lossy(),
            "snapshots/interrupted-after",
            "interrupted-after",
        );
        let history_before = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo],
            stashes: None,
        };
        let mut history_after = history_before.clone();
        let cleanup_roots =
            discard_redo_retaining_stashes(&mut history_after, "2026-09-11T00:10:00Z", 0)
                .required("prepare interrupted retention");
        write_history(&history_path, &history_before).required("write pre-recovery history");
        write_redo_retention_journal(
            redo_retention_journal_path(&history_path),
            &RedoRetentionJournal {
                version: REDO_RETENTION_JOURNAL_VERSION,
                history_path: history_path.to_string_lossy().into_owned(),
                phase: RedoRetentionJournalPhase::Prepared,
                history_before,
                history_after,
                cleanup_roots,
            },
        )
        .required("write interrupted retention journal");

        let new_operation = UndoOperation {
            event_id: "recovered-new-mutation".to_owned(),
            command: "submit".to_owned(),
            argv: Vec::new(),
            worktree: "default".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-09-11T00:11:00Z".to_owned(),
            before: snapshot_ref_at(
                &new_before.to_string_lossy(),
                "snapshots/new-before",
                "new-before",
            ),
            after: snapshot_ref_at(
                &new_after.to_string_lossy(),
                "snapshots/new-after",
                "new-after",
            ),
            worktree_extra: None,
            extra: BTreeMap::new(),
            stash: None,
        };

        record_successful_mutation_with_lock(
            &history_path,
            &lock_dir,
            &snapshot_root,
            new_operation.clone(),
            "2026-09-11T00:12:00Z",
            0,
        )
        .required("recover and record mutation");

        let history = read_history(&history_path).required("read recovered mutation history");
        assert_eq!(history.undo, vec![new_operation]);
        assert!(history.redo.is_empty());
        assert!(!interrupted_before.exists());
        assert!(!interrupted_after.exists());
        assert!(new_before.exists());
        assert!(new_after.exists());
        assert!(!redo_retention_journal_path(&history_path).exists());
        assert!(!crate::locks::is_lock_held(
            &lock_dir,
            LockOptions::default().stale_after
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_noop_settle_failure_does_not_record_successful_history() {
        let root = test_root("undo-noop-settle-failure");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let cleanup_file = snapshot_root.join("settle-failure");
        let new_before = snapshot_root.join("new-before");
        let new_after = snapshot_root.join("new-after");
        fs::create_dir_all(&new_before).required("create new before snapshot");
        fs::create_dir_all(&new_after).required("create new after snapshot");
        fs::create_dir_all(&snapshot_root).required("create snapshot root");
        fs::write(&cleanup_file, b"not a directory").required("create cleanup failure");

        let mut redo = operation();
        redo.event_id = "settle-redo".to_owned();
        redo.before = snapshot_ref_at(
            &cleanup_file.to_string_lossy(),
            "settle-failure",
            "settle-before",
        );
        redo.after = snapshot_ref_at(
            &cleanup_file.to_string_lossy(),
            "settle-failure",
            "settle-after",
        );
        let initial_history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo],
            stashes: None,
        };
        write_history(&history_path, &initial_history).required("write settle history");

        let new_operation = operation_with_event("settle-new", &new_before, &new_after);
        let error = record_successful_mutation_with_lock(
            &history_path,
            &lock_dir,
            &snapshot_root,
            new_operation.clone(),
            "2026-09-12T00:00:00Z",
            0,
        )
        .expect_err("settle cleanup failure must be returned");

        assert!(matches!(
            error,
            MutationHistoryTransactionError::Operation(error)
                if matches!(error.as_ref(), UndoError::SnapshotCleanupIo { .. })
        ));
        let committed = read_history(&history_path).required("read committed settle history");
        assert_eq!(committed.undo, vec![new_operation]);
        assert!(committed.redo.is_empty());
        assert!(new_before.exists());
        assert!(new_after.exists());
        assert!(cleanup_file.exists());
        let journal = read_redo_retention_journal(redo_retention_journal_path(&history_path))
            .required("failed cleanup root must stay queued in retention journal");
        assert_eq!(journal.phase, RedoRetentionJournalPhase::HistoryApplied);
        assert_eq!(journal.cleanup_roots, vec![cleanup_file]);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_mid_cleanup_failure_keeps_committed_history_and_queues_remaining_root() {
        let root = test_root("undo-mid-cleanup-failure");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let snapshot_root = root.join("snapshots");
        let first_dir = snapshot_root.join("redo-before");
        let second_dir = snapshot_root.join("redo-after");
        let new_before = snapshot_root.join("new-before");
        let new_after = snapshot_root.join("new-after");
        fs::create_dir_all(&first_dir).required("create first redo snapshot");
        fs::create_dir_all(&second_dir).required("create second redo snapshot");
        fs::create_dir_all(&new_before).required("create new before snapshot");
        fs::create_dir_all(&new_after).required("create new after snapshot");
        let locked_file_path = second_dir.join("locked.bin");
        fs::write(&locked_file_path, b"keep open").required("create file in second snapshot");
        // Keep an open handle on Windows (or remove dir perms on Unix) so removing
        // second_dir fails AFTER first_dir is already deleted.
        #[cfg(windows)]
        let _locked_handle = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&locked_file_path)
                .required("open exclusive handle to force mid-cleanup failure")
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&second_dir, fs::Permissions::from_mode(0o555))
                .required("make second_dir read-only");
        }

        let mut redo = operation();
        redo.event_id = "redo-mid-fail".to_owned();
        redo.before = snapshot_ref_at(&first_dir.to_string_lossy(), "redo-before", "rb");
        redo.after = snapshot_ref_at(&second_dir.to_string_lossy(), "redo-after", "ra");
        let initial_history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo],
            stashes: None,
        };
        write_history(&history_path, &initial_history).required("write initial history");

        let new_operation = operation_with_event("new-op", &new_before, &new_after);
        let error = record_successful_mutation_with_lock(
            &history_path,
            &lock_dir,
            &snapshot_root,
            new_operation.clone(),
            "2026-09-12T00:00:00Z",
            0,
        )
        .required_err("mid-cleanup failure must surface cleanup error");
        assert!(matches!(
            error,
            MutationHistoryTransactionError::Operation(inner)
                if matches!(inner.as_ref(), UndoError::SnapshotCleanupIo { .. })
        ));

        // First dir was already deleted; history MUST NOT roll back to reference it,
        // new snapshots MUST survive, and second_dir MUST remain queued in the journal.
        assert!(!first_dir.exists());
        let committed = read_history(&history_path).required("read committed history");
        assert_eq!(committed.undo, vec![new_operation]);
        assert!(committed.redo.is_empty());
        assert!(new_before.exists());
        assert!(new_after.exists());
        let journal = read_redo_retention_journal(redo_retention_journal_path(&history_path))
            .required("pending cleanup queue journal must persist");
        assert_eq!(journal.phase, RedoRetentionJournalPhase::HistoryApplied);
        assert_eq!(journal.cleanup_roots, vec![second_dir.clone()]);

        #[cfg(windows)]
        drop(_locked_handle);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&second_dir, fs::Permissions::from_mode(0o755))
                .required("restore second_dir permissions");
        }

        // Recovery drains the remaining queued cleanup root idempotently.
        recover_redo_retaining_stashes_with_lock(&history_path, &lock_dir, &snapshot_root)
            .required("recover queued cleanup root");
        assert!(!second_dir.exists());
        assert!(!redo_retention_journal_path(&history_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn cleanup_snapshot_roots_deletes_validated_children() {
        let root = test_root("cleanup-snapshot-roots");
        let snapshot_root = root.join("snapshots");
        let first = snapshot_root.join("first");
        let second = snapshot_root.join("second/nested");
        fs::create_dir_all(&first).required("create first snapshot root");
        fs::create_dir_all(&second).required("create second snapshot root");
        fs::write(first.join("payload"), b"first").required("write first payload");
        fs::write(second.join("payload"), b"second").required("write second payload");

        cleanup_snapshot_roots(&snapshot_root, &[first.clone(), second.clone()])
            .required("cleanup snapshot roots");

        assert!(!first.exists());
        assert!(!second.exists());
        assert!(snapshot_root.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn mutation_history_reclaims_relocated_snapshot_paths_after_retention_eviction() {
        let root = test_root("mutation-history-relocated-snapshots");
        let history_path = root.join("history.json");
        let lock_dir = root.join("lock");
        let previous_snapshot_root = root.join("previous").join("snapshots");
        let snapshot_root = root.join("current").join("snapshots");
        let stale_before = snapshot_root.join("stale-before");
        let stale_after = snapshot_root.join("stale-after");
        let new_before = snapshot_root.join("new-before");
        let new_after = snapshot_root.join("new-after");
        for directory in [&stale_before, &stale_after, &new_before, &new_after] {
            fs::create_dir_all(directory).required("create snapshot");
        }

        let mut stale_operation = operation_with_event("stale", &stale_before, &stale_after);
        stale_operation.before.file = previous_snapshot_root
            .join("stale-before")
            .to_string_lossy()
            .into_owned();
        stale_operation.after.file = previous_snapshot_root
            .join("stale-after")
            .to_string_lossy()
            .into_owned();
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: vec![stale_operation],
                redo: Vec::new(),
                stashes: None,
            },
        )
        .required("write relocated history");

        record_successful_mutation_with_retention(
            &history_path,
            &lock_dir,
            &snapshot_root,
            operation_with_event("new", &new_before, &new_after),
            "2026-11-23T12:00:00Z",
            UndoRetention {
                max_entries: 1,
                max_bytes: DEFAULT_UNDO_MAX_BYTES,
                min_entries: 1,
            },
        )
        .required("record mutation after workspace move");

        let history = read_history(&history_path).required("read relocated history");
        assert_eq!(history.undo.len(), 1);
        assert_eq!(history.undo[0].event_id, "new");
        assert!(!stale_before.exists());
        assert!(!stale_after.exists());
        assert!(new_before.exists());
        assert!(new_after.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn cleanup_snapshot_roots_is_idempotent_for_missing_roots() {
        let root = test_root("cleanup-snapshot-roots-missing");
        let snapshot_root = root.join("snapshots");
        let missing = snapshot_root.join("missing");
        fs::create_dir_all(&snapshot_root).required("create snapshot root");

        cleanup_snapshot_roots(&snapshot_root, std::slice::from_ref(&missing))
            .required("missing snapshot root cleanup");
        cleanup_snapshot_roots(&snapshot_root, std::slice::from_ref(&missing))
            .required("repeated missing snapshot root cleanup");

        assert!(snapshot_root.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn cleanup_snapshot_roots_validates_all_roots_before_deleting() {
        let root = test_root("cleanup-snapshot-roots-preflight");
        let snapshot_root = root.join("snapshots");
        let valid = snapshot_root.join("valid");
        let invalid = snapshot_root.join("invalid");
        fs::create_dir_all(&valid).required("create valid cleanup root");
        fs::write(valid.join("payload"), b"payload").required("write valid payload");
        fs::write(&invalid, b"not a directory").required("write invalid cleanup root");

        let error = cleanup_snapshot_roots(&snapshot_root, &[valid.clone(), invalid.clone()])
            .expect_err("invalid cleanup root must fail before deletion");

        assert!(matches!(
            error,
            UndoError::SnapshotCleanupIo { path, operation, .. }
                if path == invalid && operation == "remove"
        ));
        assert!(valid.exists());
        assert!(invalid.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn cleanup_snapshot_roots_rejects_outside_or_traversal_without_partial_cleanup() {
        let root = test_root("cleanup-snapshot-roots-rejects");
        let snapshot_root = root.join("snapshots");
        let valid = snapshot_root.join("valid");
        let outside = root.join("outside");
        fs::create_dir_all(&valid).required("create valid snapshot root");
        fs::create_dir_all(&outside).required("create outside root");

        let traversal = snapshot_root.join("../outside");
        let error = cleanup_snapshot_roots(&snapshot_root, &[valid.clone(), traversal])
            .expect_err("traversal cleanup root must be rejected");

        assert!(matches!(
            error,
            UndoError::Validation {
                field: "cleanupRoot",
                ..
            }
        ));
        assert!(valid.exists());
        assert!(outside.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_persists_duplicate_rejection_without_file_mutation() {
        let root = test_root("redo-retention-persists-duplicate");
        let history_path = root.join("history.json");
        let existing = UndoStashEntry {
            event_id: "same-event".to_owned(),
            command: "existing".to_owned(),
            recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            discarded_at: "2026-01-02T00:00:00Z".to_owned(),
            stash: snapshot_ref_at(
                &root.join("snapshots/same").to_string_lossy(),
                "snapshots/same",
                "same",
            ),
        };
        let mut redo_operation = operation();
        redo_operation.event_id = "same-event".to_owned();
        redo_operation.stash = Some(snapshot_ref_at(
            &root.join("snapshots/other").to_string_lossy(),
            "snapshots/other",
            "other",
        ));
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: Vec::new(),
                redo: vec![redo_operation],
                stashes: Some(vec![existing]),
            },
        )
        .required("write duplicate history");
        let original_bytes = fs::read(&history_path).required("read original history");

        let error =
            discard_redo_retaining_stashes_at_path(&history_path, "2026-02-04T04:05:06Z", 1)
                .expect_err("duplicate stash identity must fail closed");

        assert!(matches!(
            error,
            UndoError::DuplicateStashIdentity { identity }
                if identity == "eventId:same-event"
        ));
        assert_eq!(
            fs::read(&history_path).required("read unchanged history"),
            original_bytes
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn redo_retention_rejects_duplicate_stash_identity_without_mutating_history() {
        let existing = UndoStashEntry {
            event_id: "same-event".to_owned(),
            command: "existing".to_owned(),
            recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            discarded_at: "2026-01-02T00:00:00Z".to_owned(),
            stash: snapshot_ref_at("/repo/snapshots/same", "snapshots/same", "same"),
        };
        let mut redo_operation = operation();
        redo_operation.event_id = "same-event".to_owned();
        redo_operation.stash = Some(snapshot_ref_at(
            "/repo/snapshots/other",
            "snapshots/other",
            "other",
        ));
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo_operation],
            stashes: Some(vec![existing]),
        };
        let original = history.clone();

        let error = discard_redo_retaining_stashes(&mut history, "2026-01-07T00:00:00Z", 1)
            .expect_err("duplicate stash identity must fail closed");

        assert!(matches!(
            error,
            UndoError::DuplicateStashIdentity { identity }
                if identity == "eventId:same-event"
        ));
        assert_eq!(history, original);
    }

    #[test]
    fn missing_history_returns_empty_version_one_history() {
        let root = test_root("missing-history");
        let history = read_history(undo_history_path(&root)).required("missing history");
        assert_eq!(history, UndoHistory::default());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn history_rejects_malformed_and_unsupported_json() {
        let root = test_root("history-errors");
        let path = undo_history_path(&root);
        fs::create_dir_all(path.parent().required("history parent")).required("parent");
        fs::write(&path, b"{not-json").required("malformed");
        assert!(matches!(
            read_history(&path),
            Err(UndoError::Sidecar(SidecarError::Parse { .. }))
        ));
        fs::write(&path, br#"{"version":2,"undo":[],"redo":[]}"#).required("unsupported");
        assert!(matches!(
            read_history(&path),
            Err(UndoError::Sidecar(SidecarError::UnsupportedVersion { .. }))
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn history_write_is_atomic_and_ends_with_one_newline() {
        let root = test_root("history-write");
        let path = undo_history_path(&root);
        write_history(
            &path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: vec![operation()],
                redo: Vec::new(),
                stashes: None,
            },
        )
        .required("write history");
        let bytes = fs::read(&path).required("read history");
        assert!(bytes.ends_with(b"\n"));
        assert!(!bytes[..bytes.len() - 1].ends_with(b"\n"));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn history_move_requires_the_stack_top_and_moves_one_operation() {
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![
                UndoOperation {
                    event_id: "event-1".to_owned(),
                    ..operation()
                },
                UndoOperation {
                    event_id: "event-2".to_owned(),
                    ..operation()
                },
            ],
            redo: Vec::new(),
            stashes: None,
        };

        let moved = move_history_entry(&mut history, HistoryDirection::Undo, "event-2")
            .required("move undo entry");

        assert_eq!(moved.event_id, "event-2");
        assert_eq!(
            history
                .undo
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["event-1"]
        );
        assert_eq!(
            history
                .redo
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["event-2"]
        );

        let restored = move_history_entry(&mut history, HistoryDirection::Redo, "event-2")
            .required("move redo entry");
        assert_eq!(restored.event_id, "event-2");
        assert_eq!(history.undo.len(), 2);
        assert!(history.redo.is_empty());
    }

    #[test]
    fn history_move_rejects_missing_or_non_top_event_without_mutating() {
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation()],
            redo: Vec::new(),
            stashes: None,
        };

        assert_eq!(
            move_history_entry(&mut history, HistoryDirection::Undo, ""),
            Err(HistoryMoveError::MissingEventId {
                direction: HistoryDirection::Undo
            })
        );
        assert_eq!(
            move_history_entry(&mut history, HistoryDirection::Undo, "event-2"),
            Err(HistoryMoveError::EventMismatch {
                direction: HistoryDirection::Undo,
                requested: "event-2".to_owned(),
                expected: "event-1".to_owned()
            })
        );
        assert_eq!(history.undo.len(), 1);
        assert!(history.redo.is_empty());
    }

    #[test]
    fn history_move_drift_requires_current_snapshot_without_mutating() {
        let mut moved_operation = operation();
        moved_operation.after.state_hash = "recorded-after".to_owned();
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![moved_operation],
            redo: Vec::new(),
            stashes: None,
        };
        let original = history.clone();

        let error = move_history_entry_with_drift(
            &mut history,
            HistoryDirection::Undo,
            "event-1",
            "current-drift",
            None,
        )
        .expect_err("drift without a snapshot must fail");

        assert_eq!(
            error,
            HistoryMoveError::MissingDriftSnapshot {
                direction: HistoryDirection::Undo,
                expected: "recorded-after".to_owned(),
                actual: "current-drift".to_owned(),
            }
        );
        assert_eq!(history, original);
    }

    #[test]
    fn history_move_drift_attaches_snapshot_and_selects_undo_target() {
        let mut moved_operation = operation();
        moved_operation.before.state_hash = "recorded-before".to_owned();
        moved_operation.after.state_hash = "recorded-after".to_owned();
        let current_snapshot = UndoSnapshotRef {
            state_hash: "current-drift".to_owned(),
            ..snapshot_ref()
        };
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![moved_operation.clone()],
            redo: Vec::new(),
            stashes: None,
        };

        let transition = move_history_entry_with_drift(
            &mut history,
            HistoryDirection::Undo,
            "event-1",
            "current-drift",
            Some(current_snapshot.clone()),
        )
        .required("move drifted undo entry");

        assert_eq!(transition.restore_snapshot, moved_operation.before);
        assert_eq!(transition.operation.stash, Some(current_snapshot.clone()));
        assert_eq!(history.redo, vec![transition.operation]);
        assert!(history.undo.is_empty());
    }

    #[test]
    fn history_move_drift_redo_consumes_stash_and_selects_it() {
        let mut moved_operation = operation();
        moved_operation.before.state_hash = "recorded-before".to_owned();
        moved_operation.after.state_hash = "recorded-after".to_owned();
        let current_snapshot = UndoSnapshotRef {
            state_hash: "current-drift".to_owned(),
            ..snapshot_ref()
        };
        moved_operation.stash = Some(current_snapshot.clone());
        let mut history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![moved_operation],
            stashes: None,
        };

        let transition = move_history_entry_with_drift(
            &mut history,
            HistoryDirection::Redo,
            "event-1",
            "recorded-before",
            None,
        )
        .required("move redo entry");

        assert_eq!(transition.restore_snapshot, current_snapshot);
        assert!(transition.operation.stash.is_none());
        assert_eq!(history.undo, vec![transition.operation]);
        assert!(history.redo.is_empty());
    }

    #[test]
    fn snapshot_restore_plan_selects_and_validates_the_target_manifest() {
        let root = test_root("restore-plan");
        let snapshot =
            snapshot_path(&root, "event-1", SnapshotLabel::Before).required("snapshot path");
        let expected_manifest = manifest();
        write_snapshot_manifest(&snapshot, &expected_manifest).required("write manifest");

        let mut operation = operation();
        operation.before.file = snapshot.to_string_lossy().into_owned();
        let history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation.clone()],
            redo: Vec::new(),
            stashes: None,
        };

        let plan = prepare_history_restore(&history, HistoryDirection::Undo, "event-1")
            .required("prepare restore");

        assert_eq!(plan.operation, operation);
        assert_eq!(plan.snapshot_dir, snapshot);
        assert_eq!(plan.manifest, expected_manifest);
        assert_eq!(history.undo.len(), 1);
        assert!(history.redo.is_empty());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn snapshot_restore_plan_rejects_missing_manifest_without_mutating_history() {
        let root = test_root("restore-plan-missing");
        let mut operation = operation();
        operation.before.file = root.join("missing-snapshot").to_string_lossy().into_owned();
        let history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation],
            redo: Vec::new(),
            stashes: None,
        };
        let original = history.clone();

        let error = prepare_history_restore(&history, HistoryDirection::Undo, "event-1")
            .expect_err("missing manifest must fail");

        assert!(matches!(
            error,
            HistoryRestorePlanError::Manifest(UndoError::MissingSnapshotManifest { .. })
        ));
        assert_eq!(history, original);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn history_restore_transaction_holds_lock_until_durable_completion() {
        let root = test_root("restore-transaction");
        let lock_dir = root.join("lock");
        let history_path = root.join("history.json");
        let snapshot =
            snapshot_path(&root, "event-1", SnapshotLabel::Before).required("snapshot path");
        let expected_manifest = manifest();
        write_snapshot_manifest(&snapshot, &expected_manifest).required("write manifest");

        let mut operation = operation();
        operation.before.file = snapshot.to_string_lossy().into_owned();
        let history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation.clone()],
            redo: Vec::new(),
            stashes: None,
        };
        write_history(&history_path, &history).required("write history");

        let transaction =
            begin_history_restore(&history_path, &lock_dir, HistoryDirection::Undo, "event-1")
                .required("begin restore transaction");
        assert_eq!(transaction.plan().operation, operation);
        assert_eq!(
            read_history(&history_path).required("read preflight history"),
            history
        );

        let contention = crate::locks::LockGuard::acquire_with_options(
            &lock_dir,
            crate::locks::LockOptions::default().with_max_retries(0),
        )
        .required_err("transaction must hold the lock");
        assert!(matches!(
            contention,
            crate::locks::LockError::Contended { .. }
        ));

        transaction
            .complete_after_restore()
            .required("complete restore transaction");
        let completed = read_history(&history_path).required("read completed history");
        assert!(completed.undo.is_empty());
        assert_eq!(completed.redo, vec![operation]);
        assert!(!crate::locks::is_lock_held(
            &lock_dir,
            crate::locks::LockOptions::default().stale_after
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn history_restore_recovers_after_payload_success_history_write_failure() {
        let root = test_root("restore-transaction-recovery");
        let lock_dir = root.join("lock");
        let history_path = root.join("history.json");
        let snapshot =
            snapshot_path(&root, "event-1", SnapshotLabel::Before).required("snapshot path");
        write_snapshot_manifest(&snapshot, &manifest()).required("write manifest");

        let mut operation = operation();
        operation.before.file = snapshot.to_string_lossy().into_owned();
        let history = UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation.clone()],
            redo: Vec::new(),
            stashes: None,
        };
        write_history(&history_path, &history).required("write history");

        let transaction =
            begin_history_restore(&history_path, &lock_dir, HistoryDirection::Undo, "event-1")
                .required("begin restore transaction");
        fs::remove_file(&history_path).required("remove history file");
        fs::create_dir(&history_path).required("block history replacement");

        let error = transaction
            .complete_after_restore()
            .required_err("history write failure must be returned");
        assert!(matches!(
            error,
            HistoryRestoreTransactionError::Write(UndoError::Sidecar(SidecarError::Rename { .. }))
        ));
        assert!(history_restore_journal_path(&history_path).exists());

        assert!(matches!(
            read_history(&history_path).required_err("history directory must not parse"),
            UndoError::Sidecar(SidecarError::Read { .. })
        ));

        fs::remove_dir_all(&history_path).required("remove blocking directory");
        write_history(&history_path, &history).required("restore history after simulated failure");
        let outcome = recover_history_restore(&history_path, &lock_dir).required("recover restore");
        assert_eq!(outcome, HistoryRestoreRecoveryOutcome::Completed);
        let completed = read_history(&history_path).required("read recovered history");
        assert!(completed.undo.is_empty());
        assert_eq!(completed.redo, vec![operation]);
        assert!(!history_restore_journal_path(&history_path).exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn snapshot_manifest_round_trip_and_rejects_version_and_kind() {
        let root = test_root("manifest");
        let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("path");
        write_snapshot_manifest(&snapshot, &manifest()).required("write manifest");
        assert_eq!(
            read_snapshot_manifest(&snapshot).required("read manifest"),
            manifest()
        );
        let path = snapshot_manifest_path(&snapshot);
        let mut invalid_version: Value =
            serde_json::from_str(&fs::read_to_string(&path).required("read canonical manifest"))
                .required("parse canonical manifest");
        invalid_version["version"] = Value::from(2);
        fs::write(
            &path,
            serde_json::to_string(&invalid_version).required("serialize invalid version"),
        )
        .required("write invalid version");
        assert!(matches!(
            read_snapshot_manifest(&snapshot),
            Err(UndoError::Sidecar(SidecarError::UnsupportedVersion { .. }))
        ));
        let mut invalid_kind = invalid_version;
        invalid_kind["version"] = Value::from(1);
        invalid_kind["kind"] = Value::from("other");
        fs::write(
            &path,
            serde_json::to_string(&invalid_kind).required("serialize invalid kind"),
        )
        .required("write invalid kind");
        assert!(matches!(
            read_snapshot_manifest(&snapshot),
            Err(UndoError::Validation { field: "kind", .. })
        ));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn snapshot_drift_old_manifest_defaults_deleted_paths_and_omits_empty_list() {
        let root = test_root("snapshot-drift-manifest");
        let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("path");
        let path = snapshot_manifest_path(&snapshot);
        write_snapshot_manifest(&snapshot, &manifest()).required("write canonical manifest");
        let mut json: Value =
            serde_json::from_str(&fs::read_to_string(&path).required("read canonical manifest"))
                .required("parse canonical manifest");
        json.as_object_mut()
            .required("manifest object")
            .remove("deletedWorktreeFiles");
        fs::write(
            &path,
            serde_json::to_vec(&json).required("encode manifest without deletedWorktreeFiles"),
        )
        .required("write manifest without deletedWorktreeFiles");

        let parsed = read_snapshot_manifest(&snapshot).required("read canonical manifest");
        assert!(parsed.deleted_worktree_files.is_empty());
        let serialized = serde_json::to_string(&parsed).required("serialize parsed manifest");
        assert!(!serialized.contains("deletedWorktreeFiles"));

        // Legacy array-format manifests are rejected on normal reads until doctor migrates them.
        let legacy_json = serde_json::to_vec(&manifest()).required("encode array manifest");
        fs::write(&path, &legacy_json).required("write legacy array manifest");
        let error = read_snapshot_manifest(&snapshot)
            .required_err("normal read must reject legacy array manifest");
        assert!(error.to_string().contains("sd doctor fix"));

        let ws_paths = crate::workspace_paths::WorkspacePaths::new(&root);
        assert_eq!(
            inspect_legacy_undo_snapshot_manifests(&ws_paths)
                .required("detect legacy snapshot manifest"),
            vec![path.clone()]
        );
        assert_eq!(
            migrate_legacy_undo_snapshot_manifests_for_doctor(&ws_paths)
                .required("doctor migrates legacy snapshot manifest"),
            vec![path]
        );
        assert_eq!(
            read_snapshot_manifest(&snapshot).required("read migrated manifest"),
            manifest()
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn snapshot_paths_match_source_layout_and_labels() {
        let root = Path::new(r"C:\workspace\.sd");
        assert_eq!(
            undo_history_path(root),
            PathBuf::from(r"C:\workspace\.sd\journal\undo\history.json")
        );
        assert_eq!(
            snapshot_root(root),
            PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots")
        );
        assert_eq!(
            snapshot_path(root, "event-1", SnapshotLabel::Before).required("before"),
            PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots\event-1-before")
        );
        assert_eq!(
            snapshot_path(root, "event-1", SnapshotLabel::After).required("after"),
            PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots\event-1-after")
        );
        assert_eq!(
            snapshot_path(root, "event-1", SnapshotLabel::Current).required("current"),
            PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots\event-1-current")
        );
    }

    #[test]
    fn event_ids_reject_unsafe_path_forms_before_joining() {
        for event_id in ["", ".", "..", "a/b", r"a\b", "C:relative", "a\0b"] {
            assert!(snapshot_path(Path::new("root"), event_id, SnapshotLabel::Before).is_err());
        }
    }

    #[test]
    fn archive_paths_accept_valid_relative_names() {
        for path in ["workspace/state.json", "worktree/src/main.rs", r"a\b.txt"] {
            validate_archive_path(path).required("valid archive path");
        }
    }

    #[test]
    fn archive_paths_reject_empty_nul_absolute_and_parent_components() {
        assert!(validate_archive_path("").is_err());
        assert!(validate_archive_path("a\0b").is_err());
        let absolute = if cfg!(windows) {
            r"C:\archive\file"
        } else {
            "/archive/file"
        };
        assert!(validate_archive_path(absolute).is_err());
        assert!(validate_archive_path("../file").is_err());
        assert!(validate_archive_path("a/../file").is_err());
        if cfg!(windows) {
            assert!(validate_archive_path(r"a\..\file").is_err());
        }
    }

    #[test]
    fn snapshot_hash_empty_vector_matches_sha256() {
        assert_eq!(
            hash_snapshot_entries(&[], None),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn snapshot_hash_is_independent_of_entry_order() {
        let first = vec![
            SnapshotHashEntry::new("b", b"two".to_vec()),
            SnapshotHashEntry::new("a", b"one".to_vec()),
        ];
        let second = vec![
            SnapshotHashEntry::new("a", b"one".to_vec()),
            SnapshotHashEntry::new("b", b"two".to_vec()),
        ];
        assert_eq!(
            hash_snapshot_entries(&first, None),
            hash_snapshot_entries(&second, None)
        );
    }

    #[test]
    fn snapshot_hash_uses_nul_delimited_name_and_data_framing() {
        let entries = [SnapshotHashEntry::new("name", b"data".to_vec())];
        let mut expected = Sha256::new();
        expected.update(b"name");
        expected.update([0]);
        expected.update(b"data");
        expected.update([0]);
        assert_eq!(
            hash_snapshot_entries(&entries, None),
            hex_digest(expected.finalize())
        );
    }

    #[test]
    fn snapshot_hash_state_info_changes_the_result() {
        let entries = [SnapshotHashEntry::new("name", b"data".to_vec())];
        assert_ne!(
            hash_snapshot_entries(&entries, None),
            hash_snapshot_entries(&entries, Some("state"))
        );
    }

    #[test]
    fn workspace_json_hash_canonicalizes_keys_and_timestamps_recursively() {
        let first = [SnapshotHashEntry::new(
            "workspace/state.json",
            br#"{"updatedAt":"later","b":2,"nested":{"createdAt":1,"z":true},"createdAt":"now","a":1}"#
                .to_vec(),
        )];
        let second = [SnapshotHashEntry::new(
            "workspace/state.json",
            br#"{"a":1,"nested":{"z":true},"b":2}"#.to_vec(),
        )];
        assert_eq!(
            hash_snapshot_entries(&first, None),
            hash_snapshot_entries(&second, None)
        );
    }

    #[test]
    fn invalid_workspace_json_falls_back_to_raw_bytes() {
        let entries = [SnapshotHashEntry::new(
            "workspace/invalid.json",
            b"{not-json".to_vec(),
        )];
        let actual = hash_snapshot_entries(&entries, None);
        let mut expected = Sha256::new();
        expected.update(b"workspace/invalid.json");
        expected.update([0]);
        expected.update(b"{not-json");
        expected.update([0]);
        assert_eq!(actual, hex_digest(expected.finalize()));
    }

    #[test]
    fn non_workspace_json_remains_raw() {
        let entries = [SnapshotHashEntry::new(
            "worktree/state.json",
            br#"{"b":2,"a":1,"createdAt":"now"}"#.to_vec(),
        )];
        let actual = hash_snapshot_entries(&entries, None);
        let mut expected = Sha256::new();
        expected.update(b"worktree/state.json");
        expected.update([0]);
        expected.update(br#"{"b":2,"a":1,"createdAt":"now"}"#);
        expected.update([0]);
        assert_eq!(actual, hex_digest(expected.finalize()));
    }

    #[test]
    fn undo_hygiene_scan_distinguishes_reachable_orphan_and_in_grace_residue() {
        let root = test_root("undo-hygiene-scan");
        let now_ms = 2_000_000_000_000;
        let grace_ms = 300_000;
        let history_path = undo_history_path(&root);
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: vec![UndoOperation {
                    before: snapshot_ref_at(
                        &snapshot_root(&root)
                            .join("reachable-before")
                            .to_string_lossy(),
                        "undo/snapshots/reachable-before",
                        "reachable-before",
                    ),
                    after: snapshot_ref_at(
                        &snapshot_root(&root)
                            .join("reachable-after")
                            .to_string_lossy(),
                        "undo/snapshots/reachable-after",
                        "reachable-after",
                    ),
                    ..operation()
                }],
                redo: Vec::new(),
                stashes: None,
            },
        )
        .required("write hygiene history");
        write_hygiene_snapshot(&root, "reachable-before", "1");
        write_hygiene_snapshot(&root, "reachable-after", "1");
        write_hygiene_snapshot(&root, "orphan-old", "1");
        write_hygiene_snapshot(&root, "orphan-recent", &(now_ms - 1_000).to_string());

        let undo_dir = history_path.parent().required("undo directory");
        fs::write(
            undo_dir.join("history.json.tmp.1.1"),
            b"stale temporary history",
        )
        .required("write stale history temp");
        fs::write(
            undo_dir.join(format!("history.json.tmp.{}.2", now_ms - 1_000)),
            b"recent temporary history",
        )
        .required("write recent history temp");

        let scan = scan_undo_hygiene(&root, now_ms, grace_ms).required("scan undo hygiene residue");

        assert_eq!(scan.grace_ms, grace_ms);
        assert_eq!(scan.orphan_snapshot_dirs, 1);
        assert_eq!(scan.pending_orphan_snapshot_dirs, 1);
        assert_eq!(scan.stale_temp_files, 1);
        assert_eq!(scan.pending_temp_files, 1);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_hygiene_reachability_uses_snapshot_file_identity() {
        let root = test_root("undo-hygiene-file-identity");
        let now_ms = 2_000_000_000_000;
        let history_path = undo_history_path(&root);
        let before = snapshot_root(&root).join("actual-before");
        let after = snapshot_root(&root).join("actual-after");
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: vec![UndoOperation {
                    before: snapshot_ref_at(
                        &before.to_string_lossy(),
                        "undo/snapshots/legacy-before",
                        "actual-before",
                    ),
                    after: snapshot_ref_at(
                        &after.to_string_lossy(),
                        "undo/snapshots/legacy-after",
                        "actual-after",
                    ),
                    ..operation()
                }],
                redo: Vec::new(),
                stashes: None,
            },
        )
        .required("write file-identity hygiene history");
        write_hygiene_snapshot(&root, "actual-before", "1");
        write_hygiene_snapshot(&root, "actual-after", "1");

        let scan =
            scan_undo_hygiene(&root, now_ms, 300_000).required("scan file-identity undo hygiene");
        assert_eq!(scan.orphan_snapshot_dirs, 0);
        assert_eq!(scan.pending_orphan_snapshot_dirs, 0);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_hygiene_reclaim_removes_only_grace_expired_unreachable_residue() {
        let root = test_root("undo-hygiene-reclaim");
        let lock_dir = root.join("lock");
        let now_ms = 2_000_000_000_000;
        let grace_ms = 300_000;
        let history_path = undo_history_path(&root);
        write_history(
            &history_path,
            &UndoHistory {
                version: UNDO_VERSION,
                extra: BTreeMap::new(),
                undo: vec![UndoOperation {
                    before: snapshot_ref_at(
                        &snapshot_root(&root)
                            .join("reachable-before")
                            .to_string_lossy(),
                        "undo/snapshots/reachable-before",
                        "reachable-before",
                    ),
                    after: snapshot_ref_at(
                        &snapshot_root(&root)
                            .join("reachable-after")
                            .to_string_lossy(),
                        "undo/snapshots/reachable-after",
                        "reachable-after",
                    ),
                    ..operation()
                }],
                redo: Vec::new(),
                stashes: None,
            },
        )
        .required("write hygiene history");
        write_hygiene_snapshot(&root, "reachable-before", "1");
        write_hygiene_snapshot(&root, "reachable-after", "1");
        write_hygiene_snapshot(&root, "orphan-old", "1");
        write_hygiene_snapshot(&root, "orphan-recent", &(now_ms - 1_000).to_string());

        let undo_dir = history_path.parent().required("undo directory");
        let stale_temp = undo_dir.join("history.json.tmp.1.1");
        let recent_temp = undo_dir.join(format!("history.json.tmp.{}.2", now_ms - 1_000));
        fs::write(&stale_temp, b"stale temporary history").required("write stale history temp");
        fs::write(&recent_temp, b"recent temporary history").required("write recent history temp");

        let expected_bytes =
            fs::metadata(snapshot_root(&root).join("orphan-old").join("payload.txt"))
                .required("stat orphan payload")
                .len()
                + fs::metadata(snapshot_manifest_path(
                    snapshot_root(&root).join("orphan-old"),
                ))
                .required("stat orphan manifest")
                .len()
                + fs::metadata(&stale_temp)
                    .required("stat stale history temp")
                    .len();
        let reclaim = reclaim_undo_hygiene(&root, &lock_dir, now_ms, grace_ms)
            .required("reclaim undo hygiene");

        assert_eq!(reclaim.scan.orphan_snapshot_dirs, 1);
        assert_eq!(reclaim.scan.stale_temp_files, 1);
        assert_eq!(reclaim.removed_objects, 2);
        assert_eq!(reclaim.reclaimed_bytes, expected_bytes);
        assert!(reclaim.errors.is_empty());
        assert!(!snapshot_root(&root).join("orphan-old").exists());
        assert!(!stale_temp.exists());
        assert!(snapshot_root(&root).join("reachable-before").exists());
        assert!(snapshot_root(&root).join("reachable-after").exists());
        assert!(snapshot_root(&root).join("orphan-recent").exists());
        assert!(recent_temp.exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_hygiene_reclaim_refuses_a_contended_writer_lock() {
        let root = test_root("undo-hygiene-lock");
        let lock_dir = root.join("lock");
        let now_ms = 2_000_000_000_000;
        let history_path = undo_history_path(&root);
        write_history(&history_path, &UndoHistory::default()).required("write hygiene history");
        write_hygiene_snapshot(&root, "orphan-old", "1");
        let _lock = crate::locks::LockGuard::acquire(&lock_dir).required("hold hygiene lock");

        let error = reclaim_undo_hygiene_with_lock_options(
            &root,
            &lock_dir,
            now_ms,
            300_000,
            LockOptions::default().with_max_retries(0),
        )
        .required_err("contended hygiene reclaim must fail");

        assert!(matches!(
            error,
            UndoHygieneTransactionError::Acquire(crate::locks::LockError::Contended { .. })
        ));
        assert!(snapshot_root(&root).join("orphan-old").exists());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn undo_hygiene_parses_numeric_and_rfc3339_snapshot_timestamps() {
        assert_eq!(parse_timestamp_ms("2_000"), None);
        assert_eq!(parse_timestamp_ms("2000"), Some(2_000));
        assert_eq!(parse_timestamp_ms("1970-01-01T00:00:01.250Z"), Some(1_250));
    }

    fn write_hygiene_snapshot(root: &Path, name: &str, created_at: &str) {
        let snapshot = snapshot_root(root).join(name);
        fs::create_dir_all(&snapshot).required("create hygiene snapshot");
        fs::write(snapshot.join("payload.txt"), name.as_bytes()).required("write hygiene payload");
        write_snapshot_manifest(
            &snapshot,
            &SnapshotManifest {
                created_at: created_at.to_owned(),
                ..manifest()
            },
        )
        .required("write hygiene manifest");
    }
}
