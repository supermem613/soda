//! Settles the transaction files that version 1 left when a command stopped.
//!
//! Only the upgrade uses this. Version 2 never writes these formats.

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreJournal {
    direction: HistoryDirection,
    event_id: String,
    snapshot_dir: String,
    phase: String,
    history_after: UndoHistory,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetentionJournal {
    history_before: UndoHistory,
    history_after: UndoHistory,
}

/// A version 1 undo or redo that stopped while it changed files.
pub(super) struct Unfinished {
    pub(super) direction: HistoryDirection,
    pub(super) operation: UndoOperation,
    /// The name of the saved state that the restore was writing.
    restore: String,
}

impl Unfinished {
    fn references(&self) -> impl Iterator<Item = &UndoSnapshotRef> {
        [&self.operation.before, &self.operation.after]
            .into_iter()
            .chain(&self.operation.stash)
    }

    /// The saved state to write, and the one that the files were in before.
    fn states(&self, history: &UndoHistory) -> Option<(UndoSnapshotRef, UndoSnapshotRef)> {
        let top = history_top(history, self.direction, &self.operation.event_id).ok()?;
        let restore = self
            .references()
            .chain(&top.stash)
            .find(|reference| file_name(&reference.file) == self.restore)?;
        let source = match self.direction {
            HistoryDirection::Undo => &self.operation.after,
            HistoryDirection::Redo => &self.operation.before,
        };
        let start = self
            .operation
            .stash
            .as_ref()
            .filter(|stash| file_name(&stash.file) != self.restore)
            .unwrap_or(source);
        Some((restore.clone(), start.clone()))
    }

    /// Writes the version 2 record, so that the same undo or redo can finish. Returns false when
    /// the upgrade removed the operation.
    pub(super) fn write_record(
        &self,
        history_path: &Path,
        snapshots: &Path,
        history: &UndoHistory,
    ) -> Result<bool, String> {
        let Some((restore, start)) = self.states(history) else {
            return Ok(false);
        };
        let image = snapshots.join(file_name(&start.file));
        let rel = format!(
            "workspace/worktrees/{}/pending.json",
            self.operation.worktree
        );
        let pending = match RecoveryPayload::open(&image)
            .map_err(|error| error.to_string())?
            .read(&rel)
        {
            Ok(bytes) => {
                sidecar::parse_pending(&image, &bytes).map_err(|error| error.to_string())?
            }
            // A saved state without an opened file has no list.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                crate::workspace::default_pending_state(self.operation.recorded_at.clone())
            }
            Err(error) => return Err(format!("{}: {error}", image.display())),
        };
        write_restore_record(
            history_path,
            self.direction,
            &self.operation,
            &restore,
            &pending,
            &[],
        )
        .map_err(|error| error.to_string())?;
        Ok(true)
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

pub(super) fn retention_journal_path(history_path: &Path) -> PathBuf {
    history_path.with_file_name("redo-retention-transaction.json")
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, UndoError> {
    let (value, existed) = sidecar::read_json_strict(path, Value::Null)?;
    // A version 2 record here means that an earlier upgrade stopped after it wrote the record.
    if !existed || value.get("version").and_then(Value::as_u64) != Some(1) {
        return Ok(None);
    }
    Ok(Some(sidecar::parse_json_value(path, &value)?))
}

/// Brings `history` to the state that the interrupted command intended. The caller saves it.
/// The history decides, so a leftover file that no longer matches it changes nothing.
pub(super) fn settle(
    history_path: &Path,
    history: &mut UndoHistory,
) -> Result<Option<Unfinished>, UndoError> {
    if let Some(journal) = read::<RetentionJournal>(&retention_journal_path(history_path))? {
        if *history == journal.history_before {
            *history = journal.history_after;
        }
    }
    let Some(journal) = read::<RestoreJournal>(&restore_record_path(history_path))? else {
        return Ok(None);
    };
    let moved = match journal.direction {
        HistoryDirection::Undo => journal.history_after.redo,
        HistoryDirection::Redo => journal.history_after.undo,
    }
    .pop()
    .filter(|operation| operation.event_id == journal.event_id);
    let Some(operation) = moved else {
        return Ok(None);
    };
    if history_top(history, journal.direction, &journal.event_id).is_err() {
        return Ok(None);
    }
    let (from, to) = match journal.direction {
        HistoryDirection::Undo => (&mut history.undo, &mut history.redo),
        HistoryDirection::Redo => (&mut history.redo, &mut history.undo),
    };
    if journal.phase == "payload-applied" {
        from.pop();
        to.push(operation);
        return Ok(None);
    }
    // Only this file names the set-aside work. Without a place in the history, the upgrade would
    // delete that work together with the old data.
    if let Some(top) = from.last_mut().filter(|top| top.stash.is_none()) {
        top.stash.clone_from(&operation.stash);
    }
    Ok(Some(Unfinished {
        direction: journal.direction,
        restore: file_name(&journal.snapshot_dir).to_owned(),
        operation,
    }))
}
