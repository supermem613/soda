//! The record of an undo or redo that is changing files.
//!
//! INVARIANT: The record is written before the first change and removed after `history.json` names
//! the result. While it exists, the working files can be a mix of two saved states, so only the same
//! undo or redo may run. It repeats the whole restore, which gives the same result each time.

use super::*;

use crate::sidecar::PendingState;

pub const RESTORE_RECORD_VERSION: u32 = 2;
const KEPT_DIR: &str = "restore-kept";

/// A file that the user stopped tracking but kept. Moving HEAD can delete it, so its bytes are
/// saved first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct KeptFile {
    pub path: PathBuf,
    /// The name of the saved copy, which is the hash of its bytes.
    pub copy: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RestoreRecord {
    pub version: u32,
    pub direction: HistoryDirection,
    /// The operation as the history will show it after the restore.
    pub operation: UndoOperation,
    /// The saved state that the restore writes.
    pub restore: UndoSnapshotRef,
    /// The opened files when the restore started. The restore replaces the live list early.
    pub pending: PendingState,
    #[serde(default)]
    pub kept: Vec<KeptFile>,
}

impl RestoreRecord {
    /// The command that finishes this restore.
    pub fn command(&self) -> String {
        format!(
            "sd {} {}",
            direction_name(self.direction),
            self.operation.event_id
        )
    }

    pub fn refusal(&self) -> String {
        format!(
            "'{0}' did not finish, so files can be in a mixed state. Run '{0}' again to finish it",
            self.command()
        )
    }
}

pub fn restore_record_path(history_path: impl AsRef<Path>) -> PathBuf {
    history_path
        .as_ref()
        .with_file_name("restore-transaction.json")
}

fn kept_dir(history_path: &Path) -> PathBuf {
    history_path.with_file_name(KEPT_DIR)
}

pub fn read_restore_record(history_path: &Path) -> Result<Option<RestoreRecord>, UndoError> {
    let path = restore_record_path(history_path);
    let (value, existed) = sidecar::read_json_strict(&path, Value::Null)?;
    if !existed {
        return Ok(None);
    }
    // Check the version first, so that another format does not look like damaged data.
    let version = value.get("version").and_then(Value::as_u64).unwrap_or(0);
    validate_version(
        &path,
        u32::try_from(version).unwrap_or(0),
        RESTORE_RECORD_VERSION,
    )?;
    let record: RestoreRecord = sidecar::parse_json_value(&path, &value)?;
    validate_operation(&path, &record.operation)?;
    Ok(Some(record))
}

pub(super) fn write_restore_record(
    history_path: &Path,
    direction: HistoryDirection,
    operation: &UndoOperation,
    restore: &UndoSnapshotRef,
    pending: &PendingState,
    kept: &[(PathBuf, Vec<u8>)],
) -> Result<(), UndoError> {
    let folder = kept_dir(history_path);
    let mut files = Vec::with_capacity(kept.len());
    for (path, bytes) in kept {
        let copy = hex_digest(Sha256::digest(bytes));
        sidecar::write_bytes_atomic(&folder.join(&copy), bytes)?;
        files.push(KeptFile {
            path: path.clone(),
            copy,
        });
    }
    sidecar::write_json_atomic(
        &restore_record_path(history_path),
        &RestoreRecord {
            version: RESTORE_RECORD_VERSION,
            direction,
            operation: operation.clone(),
            restore: restore.clone(),
            pending: pending.clone(),
            kept: files,
        },
    )?;
    Ok(())
}

pub(super) fn read_kept_files(
    history_path: &Path,
    record: &RestoreRecord,
) -> Result<Vec<(PathBuf, Vec<u8>)>, UndoError> {
    record
        .kept
        .iter()
        .map(|file| {
            validate_event_id(&file.copy)?;
            let copy = kept_dir(history_path).join(&file.copy);
            let bytes = fs::read(&copy).map_err(|source| UndoError::JournalIo {
                path: copy,
                operation: "read a kept file of",
                source,
            })?;
            Ok((file.path.clone(), bytes))
        })
        .collect()
}

/// Removes the record first, because the copies are useless without it but not the reverse.
pub(super) fn remove_restore_record(history_path: &Path) -> Result<(), UndoError> {
    let path = restore_record_path(history_path);
    let folder = kept_dir(history_path);
    for (path, removed) in [
        (&path, fs::remove_file(&path)),
        (&folder, fs::remove_dir_all(&folder)),
    ] {
        match removed {
            Ok(()) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(UndoError::JournalIo {
                    path: path.clone(),
                    operation: "remove",
                    source,
                });
            }
        }
    }
    Ok(())
}

/// Returns the restore that still must finish. Removes the record of a finished one.
pub fn settle_restore_record(
    history_path: impl AsRef<Path>,
    lock_dir: impl AsRef<Path>,
) -> Result<Option<RestoreRecord>, HistoryRestoreTransactionError> {
    let history_path = history_path.as_ref();
    if !restore_record_path(history_path).exists() {
        return Ok(None);
    }
    // The lock waits for a running undo in another process. Its record is gone afterwards.
    let mut lock = LockGuard::acquire(lock_dir).map_err(HistoryRestoreTransactionError::Acquire)?;
    let unfinished =
        match read_restore_record(history_path).map_err(HistoryRestoreTransactionError::Journal)? {
            Some(record) => {
                let history =
                    read_history(history_path).map_err(HistoryRestoreTransactionError::History)?;
                if history_top(&history, record.direction, &record.operation.event_id).is_ok() {
                    Some(record)
                } else {
                    // The history already moved, or a repair removed the operation.
                    remove_restore_record(history_path)
                        .map_err(HistoryRestoreTransactionError::Cleanup)?;
                    None
                }
            }
            None => None,
        };
    lock.release()
        .map_err(HistoryRestoreTransactionError::Release)?;
    Ok(unfinished)
}
