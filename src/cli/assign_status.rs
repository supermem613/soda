use super::*;
use std::collections::HashMap;

#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static TEST_ASSIGN_FULL_STATUS_SCAN_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    static ASSIGN_STATUS_FILE_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_test_assign_full_status_scan_count() {
    TEST_ASSIGN_FULL_STATUS_SCAN_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn reset_test_assign_status_file_count() {
    ASSIGN_STATUS_FILE_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn test_assign_full_status_scan_count() -> usize {
    TEST_ASSIGN_FULL_STATUS_SCAN_COUNT.with(Cell::get)
}

#[cfg(test)]
pub(crate) fn test_assign_status_file_count() -> usize {
    ASSIGN_STATUS_FILE_COUNT.with(Cell::get)
}

#[cfg(test)]
fn record_test_assign_full_status_scan() {
    TEST_ASSIGN_FULL_STATUS_SCAN_COUNT.with(|count| count.set(count.get().saturating_add(1)));
}

#[cfg(test)]
pub(super) fn record_test_assign_status_file() {
    ASSIGN_STATUS_FILE_COUNT.with(|count| count.set(count.get().saturating_add(1)));
}

pub(super) struct AssignStatusEntry {
    pub(super) status: Status,
    pub(super) canonical_path: String,
    pub(super) moved_from: Option<String>,
}

pub(super) struct AssignStatusSnapshot {
    pub(super) entries: HashMap<String, AssignStatusEntry>,
    pub(super) native_moves: HashMap<String, String>,
}

impl AssignStatusSnapshot {
    pub(super) fn capture(context: &WorkspaceContext) -> Result<Self, CliCommandError> {
        Self::capture_scoped(context, None)
    }

    pub(super) fn capture_scoped(
        context: &WorkspaceContext,
        pathspecs: Option<&[String]>,
    ) -> Result<Self, CliCommandError> {
        let scoped = pathspecs.filter(|specs| !specs.is_empty());
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .renames_head_to_index(true)
            .renames_index_to_workdir(true);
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
        let status_repository = fast_repo
            .as_ref()
            .unwrap_or_else(|| context.repository.native_repository());
        #[cfg(test)]
        if scoped.is_none() {
            record_test_assign_full_status_scan();
        }
        let statuses = status_repository
            .statuses(Some(&mut options))
            .map_err(|error| {
                CliCommandError::Failed(format!("could not read worktree status: {error}"))
            })?;
        let mut entries = HashMap::new();
        let mut native_moves = HashMap::new();
        let mut needs_unscoped_rename_check = false;
        for entry in statuses.iter() {
            let raw_status = entry.status();
            // WHY: A newly added or untracked file inside a scoped directory could be the
            // destination of a cross-directory native move whose source lies outside the scope.
            // Fall back to an unscoped scan only when such a candidate exists.
            if scoped.is_some()
                && raw_status.intersects(Status::WT_NEW | Status::INDEX_NEW)
                && !raw_status.intersects(Status::WT_RENAMED | Status::INDEX_RENAMED)
            {
                needs_unscoped_rename_check = true;
            }
            let rename_delta = if raw_status.contains(Status::WT_RENAMED) {
                entry.index_to_workdir()
            } else if raw_status.contains(Status::INDEX_RENAMED) {
                entry.head_to_index()
            } else {
                None
            };
            let canonical_path = if let Some(delta) = rename_delta.as_ref() {
                let path = delta.new_file().path().and_then(|path| path.to_str());
                match path {
                    Some(path) => normalize_workspace_path_preserving_case(path),
                    None => {
                        return Err(CliCommandError::Failed(
                            "Git rename destination is missing or is not UTF-8".to_owned(),
                        ));
                    }
                }
            } else {
                match entry.path() {
                    Ok(path) => normalize_workspace_path_preserving_case(path),
                    Err(error) => {
                        return Err(CliCommandError::Failed(format!(
                            "could not read Git worktree path: {error}"
                        )));
                    }
                }
            };
            let moved_from = rename_delta
                .as_ref()
                .and_then(|delta| delta.old_file().path())
                .and_then(|path| path.to_str())
                .map(normalize_workspace_path_preserving_case);
            let normalized = normalize_workspace_path(&canonical_path);
            entries
                .entry(normalized.clone())
                .or_insert(AssignStatusEntry {
                    status: raw_status,
                    canonical_path,
                    moved_from: moved_from.clone(),
                });
            if let Some(old_path) = moved_from {
                native_moves.entry(normalized).or_insert(old_path);
            }
        }
        if needs_unscoped_rename_check {
            return Self::capture_scoped(context, None);
        }
        Ok(Self {
            entries,
            native_moves,
        })
    }
}

pub(super) fn opened_file_may_be_native_move(
    state: &PendingState,
    repo_root: &Path,
    requested_path: &str,
) -> bool {
    let requested_normalized = normalize_workspace_path(requested_path);
    state.changelists.values().any(|change| {
        change.files.iter().any(|file| {
            file.action == "add"
                && normalize_workspace_path(&state_relative_path(repo_root, &file.workspace_path))
                    == requested_normalized
        })
    })
}

pub(super) fn ensure_assign_status_snapshot<'a>(
    snapshot: &'a mut Option<AssignStatusSnapshot>,
    context: &WorkspaceContext,
) -> Result<&'a AssignStatusSnapshot, CliCommandError> {
    if snapshot.is_none() {
        *snapshot = Some(AssignStatusSnapshot::capture(context)?);
    }
    match snapshot.as_ref() {
        Some(snapshot) => Ok(snapshot),
        None => Err(CliCommandError::Failed(
            "could not capture assign status snapshot".to_owned(),
        )),
    }
}

#[derive(Default)]
pub(super) struct AssignHeadCache<'repo> {
    head_commit: Option<git2::Oid>,
    head_tree: Option<git2::Tree<'repo>>,
}

impl<'repo> AssignHeadCache<'repo> {
    pub(super) fn lookup_blob(
        &mut self,
        context: &'repo WorkspaceContext,
        requested_path: &str,
        canonical_requested: &str,
    ) -> Result<Option<git2::Oid>, CliCommandError> {
        if self.head_commit.is_none() {
            let head = context.repository.head_commit().map_err(|error| {
                CliCommandError::Failed(format!(
                    "could not read HEAD for {requested_path}: {error}"
                ))
            })?;
            self.head_commit = Some(head);
        }
        if self.head_tree.is_none() {
            let native = context.repository.native_repository();
            let head = match self.head_commit {
                Some(head) => head,
                None => {
                    return Err(CliCommandError::Failed(format!(
                        "could not read HEAD for {requested_path}"
                    )));
                }
            };
            let commit = native.find_commit(head).map_err(|error| {
                CliCommandError::Failed(format!(
                    "could not read HEAD for {requested_path}: {error}"
                ))
            })?;
            let tree = commit.tree().map_err(|error| {
                CliCommandError::Failed(format!("could not resolve {requested_path}: {error}"))
            })?;
            self.head_tree = Some(tree);
        }
        let tree = match self.head_tree.as_ref() {
            Some(tree) => tree,
            None => {
                return Err(CliCommandError::Failed(format!(
                    "could not resolve {requested_path}"
                )));
            }
        };
        match tree.get_path(Path::new(canonical_requested)) {
            Ok(entry) if entry.kind() == Some(git2::ObjectType::Blob) => Ok(Some(entry.id())),
            Ok(_) => Ok(None),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(error) => Err(CliCommandError::Failed(format!(
                "could not resolve {requested_path}: {error}"
            ))),
        }
    }
}
