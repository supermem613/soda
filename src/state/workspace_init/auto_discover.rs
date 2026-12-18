use super::WorkspaceContext;
use crate::sidecar::{OpenedFile, PendingState};
use crate::workspace::{
    classify_workspace_bytes, classify_workspace_file, normalize_workspace_path, DEFAULT_CHANGELIST,
};
use crate::CliCommandError;
use git2::{Status, StatusOptions};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) fn reconcile_auto_discovered_submit_files(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    pathspecs: Option<&[String]>,
) -> Result<bool, CliCommandError> {
    reconcile_auto_discovered_submit_files_scoped(
        context,
        state,
        timestamp,
        &BTreeSet::new(),
        pathspecs,
    )
}

pub(crate) fn reconcile_auto_discovered_submit_files_forced(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
) -> Result<bool, CliCommandError> {
    reconcile_auto_discovered_submit_files_scoped(context, state, timestamp, forced_paths, None)
}

pub(crate) fn reconcile_auto_discovered_submit_files_scoped(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
    pathspecs: Option<&[String]>,
) -> Result<bool, CliCommandError> {
    let repository = context.repository.native_repository();
    let scoped = pathspecs
        .filter(|specs| !specs.is_empty() && specs.iter().all(|spec| !spec.contains('\0')));
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    if let Some(specs) = scoped {
        options.disable_pathspec_match(true);
        for spec in specs {
            options.pathspec(spec);
        }
    }
    let fast_repo = if scoped.is_some() {
        None
    } else {
        context
            .repository
            .open_fast_clean_status_repository()
            .map_err(|error| {
                CliCommandError::Failed(format!("could not read worktree status: {error}"))
            })?
    };
    if fast_repo.is_some() {
        options.no_refresh(true);
    }
    let status_repository = fast_repo.as_ref().unwrap_or(repository);
    let statuses = status_repository
        .statuses(Some(&mut options))
        .map_err(|error| {
            CliCommandError::Failed(format!("could not read worktree status: {error}"))
        })?;
    let head_tree = repository.head().and_then(|head| head.peel_to_tree()).ok();
    let mut moved_from_paths = BTreeSet::new();
    let mut untrack_paths = BTreeSet::new();
    let mut default_opened_paths = std::collections::HashSet::new();
    for (name, changelist) in &state.changelists {
        for file in &changelist.files {
            if name == DEFAULT_CHANGELIST {
                default_opened_paths.insert(normalize_workspace_path(&file.workspace_path));
            }
            if file.action == "move" {
                if let Some(moved_from) = file.moved_from.as_deref() {
                    moved_from_paths.insert(normalize_workspace_path(moved_from));
                }
            } else if file.action == crate::workspace::UNTRACK_ACTION {
                untrack_paths.insert(normalize_workspace_path(&file.workspace_path));
            }
        }
    }
    let mut discovered = Vec::new();
    let mut has_staged_or_conflicted = false;
    let mut normalizer = context.repository.worktree_status_normalizer();

    for entry in statuses.iter() {
        let raw_status = entry.status();
        if raw_status.intersects(
            Status::INDEX_NEW
                | Status::INDEX_MODIFIED
                | Status::INDEX_DELETED
                | Status::INDEX_RENAMED
                | Status::INDEX_TYPECHANGE
                | Status::CONFLICTED,
        ) {
            has_staged_or_conflicted = true;
        }
        let raw_path = entry.path().map_err(|error| {
            CliCommandError::Failed(format!("could not read Git worktree path: {error}"))
        })?;
        let workspace_path = raw_path.replace('\\', "/");
        let normalized_path = normalize_workspace_path(&workspace_path);
        if normalized_path == ".sd" || normalized_path.starts_with(".sd/") {
            continue;
        }
        if moved_from_paths.contains(&normalized_path)
            || untrack_paths.contains(&normalized_path)
            || default_opened_paths.contains(&normalized_path)
        {
            continue;
        }
        let status = if forced_paths.contains(&normalized_path) {
            let mut forced = entry.status();
            if !forced.intersects(
                Status::WT_MODIFIED
                    | Status::WT_NEW
                    | Status::WT_DELETED
                    | Status::WT_RENAMED
                    | Status::WT_TYPECHANGE,
            ) {
                forced.insert(Status::WT_MODIFIED);
            }
            forced
        } else {
            normalizer
                .normalize(Path::new(&workspace_path), entry.status())
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
        };
        if !status.intersects(
            Status::WT_NEW
                | Status::WT_MODIFIED
                | Status::WT_DELETED
                | Status::WT_RENAMED
                | Status::WT_TYPECHANGE,
        ) {
            continue;
        }
        if !state.changelists.contains_key(DEFAULT_CHANGELIST) {
            return Err(CliCommandError::Failed(
                "default changelist does not exist".to_owned(),
            ));
        }

        let named_files = state
            .changelists
            .iter()
            .filter(|(name, _)| name.as_str() != DEFAULT_CHANGELIST)
            .flat_map(|(_, changelist)| changelist.files.iter())
            .filter(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
            .collect::<Vec<_>>();
        let action = if status.contains(Status::WT_RENAMED) {
            "move"
        } else if status.contains(Status::WT_NEW) {
            "add"
        } else if status.contains(Status::WT_DELETED) {
            "delete"
        } else {
            "edit"
        };
        if !named_files.is_empty() {
            let head = context
                .repository
                .read_head_worktree_form(Path::new(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let work = context
                .repository
                .read_worktree_bytes(Path::new(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if !named_files.iter().any(|file| {
                crate::workspace_ops::file_has_visible_chunks_for_changelist(
                    state,
                    DEFAULT_CHANGELIST,
                    file,
                    head.as_deref(),
                    work.as_deref(),
                )
            }) {
                continue;
            }
        }

        let head_entry = if action == "add" {
            None
        } else {
            head_tree
                .as_ref()
                .and_then(|tree| tree.get_path(Path::new(&workspace_path)).ok())
        };
        let file_type = if action == "delete" {
            head_entry
                .as_ref()
                .and_then(|entry| repository.find_blob(entry.id()).ok())
                .map(|blob| classify_workspace_bytes(Path::new(&workspace_path), blob.content()))
                .unwrap_or_else(|| classify_workspace_bytes(Path::new(&workspace_path), &[]))
                .as_str()
                .to_owned()
        } else {
            classify_workspace_file(context.repo_root.join(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                .as_str()
                .to_owned()
        };
        let have_rev = if action == "add" {
            "0".to_owned()
        } else {
            head_entry
                .as_ref()
                .map(|entry| entry.id().to_string())
                .unwrap_or_else(|| "head".to_owned())
        };
        let depot_path = format!("//depot/{workspace_path}");
        discovered.push(OpenedFile {
            workspace_path,
            depot_path,
            action: action.to_owned(),
            file_type,
            have_rev,
            opened_at: timestamp.to_owned(),
            auto: Some(true),
            moved_from: None,
        });
    }
    normalizer
        .finish()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;

    if !discovered.is_empty() {
        let default = state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .ok_or_else(|| {
                CliCommandError::Failed("default changelist does not exist".to_owned())
            })?;
        default.files.extend(discovered);
        default.updated_at = timestamp.to_owned();
    }
    Ok(has_staged_or_conflicted)
}

pub(crate) fn reconcile_auto_discovered_files(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
) -> Result<(), CliCommandError> {
    reconcile_auto_discovered_submit_files(context, state, timestamp, None).map(|_| ())
}

pub(crate) fn reconcile_auto_discovered_files_scoped(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    pathspecs: Option<&[String]>,
) -> Result<(), CliCommandError> {
    reconcile_auto_discovered_submit_files_scoped(
        context,
        state,
        timestamp,
        &BTreeSet::new(),
        pathspecs,
    )
    .map(|_| ())
}

pub(crate) fn reconcile_auto_discovered_files_with_lock(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    reconcile_auto_discovered_files_with_forced_lock(context, timestamp, &BTreeSet::new())
}

pub(crate) fn reconcile_auto_discovered_files_scoped_with_lock(
    context: &WorkspaceContext,
    timestamp: &str,
    pathspecs: Option<&[String]>,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    context.store.with_pending_lock(timestamp, |state| {
        reconcile_auto_discovered_submit_files_scoped(
            context,
            state,
            timestamp,
            &BTreeSet::new(),
            pathspecs,
        )
        .map(|_| ())
        .map_err(|error| crate::workspace_store::WorkspaceStoreError::Reconcile(error.message()))
    })
}

pub(crate) fn reconcile_auto_discovered_files_with_forced_lock(
    context: &WorkspaceContext,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    context.store.with_pending_lock(timestamp, |state| {
        reconcile_auto_discovered_submit_files_forced(context, state, timestamp, forced_paths)
            .map(|_| ())
            .map_err(|error| {
                crate::workspace_store::WorkspaceStoreError::Reconcile(error.message())
            })
    })
}
