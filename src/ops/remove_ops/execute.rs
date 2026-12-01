use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::conflicts::read_carried_conflicts;
use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
use crate::workspace::{normalize_workspace_path, DEFAULT_CHANGELIST, UNTRACK_ACTION};
use crate::workspace_init::WorkspaceContext;
use crate::workspace_paths::WorkspacePaths;

use super::{RemoveError, RemovePlan};

pub fn snapshot_paths(plan: &RemovePlan) -> Vec<String> {
    if plan.keep_local {
        // Keep-local removals never capture or overwrite retained worktree bytes.
        Vec::new()
    } else {
        plan.files.iter().map(|file| file.path.clone()).collect()
    }
}

pub fn execute_plain_disk_deletes(
    repo_root: &Path,
    plan: &RemovePlan,
) -> Result<Vec<(PathBuf, Vec<u8>)>, RemoveError> {
    if plan.keep_local {
        return Ok(Vec::new());
    }
    let mut backups = Vec::with_capacity(plan.files.len());
    for item in &plan.files {
        let absolute = repo_root.join(&item.path);
        let bytes = fs::read(&absolute).map_err(|error| {
            RemoveError::Failed(format!("could not read '{}': {error}", item.path))
        })?;
        backups.push((absolute, bytes));
    }
    let mut deleted: Vec<(PathBuf, Vec<u8>)> = Vec::with_capacity(backups.len());
    for (absolute, bytes) in backups {
        if let Err(error) = fs::remove_file(&absolute) {
            let _ = restore_disk_backups(&deleted);
            return Err(RemoveError::Failed(format!(
                "could not remove '{}': {error}",
                absolute.display()
            )));
        }
        deleted.push((absolute, bytes));
    }
    Ok(deleted)
}

pub fn restore_disk_backups(backups: &[(PathBuf, Vec<u8>)]) -> Result<(), RemoveError> {
    for (path, bytes) in backups.iter().rev() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                RemoveError::Failed(format!(
                    "could not restore parent '{}': {error}",
                    parent.display()
                ))
            })?;
        }
        fs::write(path, bytes).map_err(|error| {
            RemoveError::Failed(format!("could not restore '{}': {error}", path.display()))
        })?;
    }
    Ok(())
}

pub fn apply_pending_removes(
    context: &WorkspaceContext,
    plan: &RemovePlan,
    timestamp: &str,
) -> Result<(), RemoveError> {
    let repo_root = context.repo_root.clone();
    let target_cl = plan.changelist.clone();
    let keep_local = plan.keep_local;
    let files = plan.files.clone();
    let selected_paths: Vec<String> = files.iter().map(|item| item.path.clone()).collect();
    let ts = timestamp.to_owned();
    let workspace_root = context.store.workspace_root();
    let worktree = context.worktree.clone();
    let action = if keep_local { UNTRACK_ACTION } else { "delete" };

    context
        .store
        .with_pending_lock(timestamp, move |state| {
            if let Err(error) = validate_ownership_and_conflicts_raw(
                &repo_root,
                &workspace_root,
                &worktree,
                state,
                &selected_paths,
                &target_cl,
                keep_local,
            ) {
                return Err(crate::workspace_store::WorkspaceStoreError::Reconcile(
                    match error {
                        RemoveError::Invalid(message) | RemoveError::Failed(message) => message,
                    },
                ));
            }
            if keep_local {
                let selected_folded: BTreeSet<String> = selected_paths
                    .iter()
                    .map(|path| normalize_workspace_path(path))
                    .collect();
                if let Some(default_cl) = state.changelists.get_mut(DEFAULT_CHANGELIST) {
                    let before = default_cl.files.len();
                    default_cl.files.retain(|file| {
                        let rel = pending_rel(&repo_root, &file.workspace_path);
                        let is_selected = selected_folded.contains(&normalize_workspace_path(&rel));
                        !(is_selected && file.action == "edit" && file.auto == Some(true))
                    });
                    if default_cl.files.len() != before {
                        default_cl.updated_at = ts.clone();
                    }
                }
            }
            let changelist = state
                .changelists
                .entry(target_cl.clone())
                .or_insert_with(|| PendingChangelist {
                    description: String::new(),
                    files: Vec::new(),
                    created_at: ts.clone(),
                    updated_at: ts.clone(),
                    blocks: None,
                });
            for item in &files {
                changelist.files.push(OpenedFile {
                    workspace_path: item.path.clone(),
                    depot_path: format!("//depot/{}", item.path),
                    action: action.to_owned(),
                    file_type: item.file_type.clone(),
                    have_rev: item.head_oid.clone(),
                    opened_at: ts.clone(),
                    auto: None,
                    moved_from: None,
                });
            }
            changelist.updated_at = ts.clone();
            Ok(())
        })
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    Ok(())
}

pub(super) fn validate_ownership_and_conflicts(
    context: &WorkspaceContext,
    pending: &PendingState,
    selected: &[String],
    target_cl: &str,
    keep_local: bool,
) -> Result<(), RemoveError> {
    validate_ownership_and_conflicts_raw(
        &context.repo_root,
        &context.store.workspace_root(),
        &context.worktree,
        pending,
        selected,
        target_cl,
        keep_local,
    )
}

fn validate_ownership_and_conflicts_raw(
    repo_root: &Path,
    workspace_root: &Path,
    worktree: &str,
    pending: &PendingState,
    selected: &[String],
    _target_cl: &str,
    keep_local: bool,
) -> Result<(), RemoveError> {
    let paths = WorkspacePaths::new(workspace_root);
    let carried = read_carried_conflicts(&paths.conflicts_path(worktree))
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    for path in selected {
        let folded = normalize_workspace_path(path);
        if carried
            .iter()
            .any(|conflict| normalize_workspace_path(&conflict.path) == folded)
        {
            return Err(RemoveError::Invalid(format!(
                "remove path '{path}' has an unresolved carried conflict"
            )));
        }
        let depot = format!("//depot/{path}");
        let depot_folded = normalize_workspace_path(&depot);
        if pending.chunk_ownership.as_ref().is_some_and(|ownership| {
            ownership.iter().any(|(key, assignments)| {
                normalize_workspace_path(key) == depot_folded && !assignments.is_empty()
            })
        }) || pending.ownership.as_ref().is_some_and(|ownership| {
            ownership
                .keys()
                .any(|key| normalize_workspace_path(key) == depot_folded)
        }) {
            return Err(RemoveError::Invalid(format!(
                "remove path '{path}' has explicit chunk ownership"
            )));
        }
        for (cl_name, cl) in &pending.changelists {
            for opened in &cl.files {
                let opened_rel = pending_rel(repo_root, &opened.workspace_path);
                let matches_path = normalize_workspace_path(&opened_rel) == folded;
                let matches_moved_from = opened.moved_from.as_deref().is_some_and(|origin| {
                    normalize_workspace_path(&pending_rel(repo_root, origin)) == folded
                });
                if !matches_path && !matches_moved_from {
                    continue;
                }
                let transferable_auto_edit = keep_local
                    && matches_path
                    && !matches_moved_from
                    && cl_name == DEFAULT_CHANGELIST
                    && opened.action == "edit"
                    && opened.auto == Some(true);
                if !transferable_auto_edit {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{path}' is already opened in changelist '{cl_name}'"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn pending_rel(repo_root: &Path, raw: &str) -> String {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        if let Ok(stripped) = candidate.strip_prefix(repo_root) {
            return stripped.to_string_lossy().replace('\\', "/");
        }
    }
    raw.replace('\\', "/")
}
