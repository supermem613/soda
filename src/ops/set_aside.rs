//! Work that undo or redo set aside and that no undo or redo step brings back.

use std::path::Path;

use git2::Oid;
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::shelf::{ShelfAction, ShelfFileRecord, ShelfFileType};
use crate::undo::{read_history, read_snapshot_manifest, RecoveryPayload, UndoStashEntry};
use crate::workspace::{classify_workspace_bytes, WorkspaceFileType};
use crate::workspace_paths::WorkspacePaths;

/// Lists the entries that hold file changes, oldest first.
pub(crate) fn list(
    repository: &GitRepository,
    paths: &WorkspacePaths,
) -> Result<Vec<Value>, String> {
    let _sample = crate::perf::sample("recovery:set-aside");
    let history =
        read_history(paths.journal_undo_history_path()).map_err(|error| error.to_string())?;
    let mut records = Vec::new();
    for entry in history.stashes.unwrap_or_default() {
        let mut record = json!({
            "kind": "set-aside",
            "eventId": entry.event_id,
            "command": entry.command,
            "setAsideAt": entry.discarded_at,
            "recoveryCommand": format!("sd recovery shelve {}", entry.event_id),
        });
        match changed_files(repository, &entry) {
            Ok(files) if files.is_empty() => continue,
            Ok(files) => record["fileCount"] = json!(files.len()),
            Err(error) => record["error"] = json!(error),
        }
        records.push(record);
    }
    Ok(records)
}

/// Returns the files that differ from the commit that was current when they were set aside.
pub(crate) fn changed_files(
    repository: &GitRepository,
    entry: &UndoStashEntry,
) -> Result<Vec<ShelfFileRecord>, String> {
    let location = Path::new(&entry.stash.file);
    let manifest = read_snapshot_manifest(location).map_err(|error| error.to_string())?;
    let payload = RecoveryPayload::open(location).map_err(|error| error.to_string())?;
    let tree = manifest
        .head
        .as_deref()
        .map(|head| Oid::from_str(head).map_err(|error| error.to_string()))
        .transpose()?
        .map(|head| repository.tree_for_commit(head))
        .transpose()
        .map_err(|error| error.to_string())?;
    let committed = |path: &str| match &tree {
        Some(tree) => repository
            .read_blob_from_tree(tree, Path::new(path))
            .map(|blob| blob.map(|(_, bytes)| bytes))
            .map_err(|error| error.to_string()),
        None => Ok(None),
    };
    let file_type = |path: &str, bytes: &[u8]| match classify_workspace_bytes(
        repository_path(repository, path),
        bytes,
    ) {
        WorkspaceFileType::Text => Ok(ShelfFileType::Text),
        WorkspaceFileType::Binary => Ok(ShelfFileType::Binary),
        WorkspaceFileType::Symlink => Err(format!("{path} - a shelf cannot hold a symlink")),
    };

    // One session for all files, because a Git filter process is slow to start.
    let mut clean_session = repository.read_only_clean_session();
    let mut files = Vec::new();
    for reference in &manifest.worktree_files {
        let Some(path) = reference.rel.strip_prefix("worktree/") else {
            continue;
        };
        let bytes = payload
            .read(&reference.rel)
            .map_err(|error| format!("{path} - {error}"))?;
        let original = committed(path)?;
        if let Some(original) = &original {
            let clean = clean_session
                .clean_worktree_form(Path::new(path), &bytes)
                .map_err(|error| error.to_string())?;
            if clean == *original {
                continue;
            }
        }
        let action = match original {
            Some(_) => ShelfAction::Edit,
            None => ShelfAction::Add,
        };
        let kind = file_type(path, &bytes)?;
        let depot = format!("//depot/{path}");
        files.push(ShelfFileRecord::new(
            action,
            kind,
            depot,
            Some(bytes),
            original,
        ));
    }
    clean_session.finish().map_err(|error| error.to_string())?;
    for path in &manifest.deleted_worktree_files {
        let Some(original) = committed(path)? else {
            continue;
        };
        let kind = file_type(path, &original)?;
        // A shelf stores no content for a deleted binary file.
        let original = matches!(kind, ShelfFileType::Text).then_some(original);
        let depot = format!("//depot/{path}");
        files.push(ShelfFileRecord::new(
            ShelfAction::Delete,
            kind,
            depot,
            None,
            original,
        ));
    }
    Ok(files)
}

fn repository_path(repository: &GitRepository, path: &str) -> std::path::PathBuf {
    let worktree = repository.info().worktree.clone().unwrap_or_default();
    worktree.join(path)
}
