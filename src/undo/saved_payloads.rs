//! Reads state files from recovery images without the undo history, because the history can be
//! damaged at the same time.

use super::*;

use crate::workspace_paths::WorkspacePaths;

/// Returns the newest saved copy of `payload` that `accept` can use.
pub(crate) fn newest_saved_payload<T>(
    paths: &WorkspacePaths,
    payload: &str,
    accept: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut images = fs::read_dir(paths.journal_undo_snapshots_root())
        .ok()?
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect::<Vec<_>>();
    images.sort();
    images.iter().rev().find_map(|(_, path)| {
        let bytes = RecoveryPayload::open(path).ok()?.read(payload).ok()?;
        accept(&bytes)
    })
}

/// Returns one entry of a damaged history if it is complete.
pub(crate) fn readable_operation(path: &Path, entry: &Value) -> Option<UndoOperation> {
    let operation = serde_json::from_value::<UndoOperation>(entry.clone()).ok()?;
    validate_operation(path, &operation).ok()?;
    Some(operation)
}
