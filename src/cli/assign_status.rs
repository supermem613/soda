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
        let _sample = crate::perf::sample("git:status");
        let scoped = pathspecs.filter(|specs| !specs.is_empty());
        #[cfg(test)]
        if scoped.is_none() {
            record_test_assign_full_status_scan();
        }
        let statuses = context
            .repository
            .rename_status_entries(scoped)
            .map_err(|error| {
                CliCommandError::Failed(format!("could not read worktree status: {error}"))
            })?;
        let failed = |error: crate::git_engine::GitRepositoryError| {
            CliCommandError::Failed(format!("could not compare worktree files: {error}"))
        };
        // libgit2 reports an unchanged file as edited when its checkout form differs from its
        // commit and the index has an old time for it.
        let edited = statuses
            .iter()
            .filter(|entry| entry.status == Status::WT_MODIFIED)
            .filter_map(|entry| entry.path.as_ref().ok())
            .map(|path| normalize_workspace_path_preserving_case(path))
            .collect::<Vec<_>>();
        let mut normalizer = context.repository.worktree_status_normalizer();
        normalizer.prepare_edited(&edited).map_err(failed)?;
        let mut entries = HashMap::new();
        let mut native_moves = HashMap::new();
        let mut needs_unscoped_rename_check = false;
        for entry in statuses {
            let raw_status = entry.status;
            if entry
                .path
                .as_deref()
                .is_ok_and(crate::git_engine::is_nested_repository_entry)
            {
                continue;
            }
            // WHY: A newly added or untracked file inside a scoped directory could be the
            // destination of a cross-directory native move whose source lies outside the scope.
            // Fall back to an unscoped scan only when such a candidate exists.
            if scoped.is_some()
                && raw_status.intersects(Status::WT_NEW | Status::INDEX_NEW)
                && !raw_status.intersects(Status::WT_RENAMED | Status::INDEX_RENAMED)
            {
                needs_unscoped_rename_check = true;
            }
            let canonical_path = match entry.path {
                Ok(path) => normalize_workspace_path_preserving_case(&path),
                Err(error) => {
                    return Err(CliCommandError::Failed(format!(
                        "could not read Git worktree path: {error}"
                    )));
                }
            };
            let moved_from = entry
                .moved_from
                .as_deref()
                .map(normalize_workspace_path_preserving_case);
            let status = normalizer
                .normalize(Path::new(&canonical_path), raw_status)
                .map_err(failed)?;
            if status.is_empty() {
                continue;
            }
            let normalized = normalize_workspace_path(&canonical_path);
            entries
                .entry(normalized.clone())
                .or_insert(AssignStatusEntry {
                    status,
                    canonical_path,
                    moved_from: moved_from.clone(),
                });
            if let Some(old_path) = moved_from {
                native_moves.entry(normalized).or_insert(old_path);
            }
        }
        normalizer.finish().map_err(failed)?;
        if needs_unscoped_rename_check {
            return Self::capture_scoped(context, None);
        }
        Ok(Self {
            entries,
            native_moves,
        })
    }
}

pub(super) fn repo_may_have_deleted_tracked_files(
    cache: &mut Option<bool>,
    context: &WorkspaceContext,
) -> bool {
    if let Some(value) = *cache {
        return value;
    }
    let may_have_deleted = compute_repo_may_have_deleted_tracked_files(context);
    *cache = Some(may_have_deleted);
    may_have_deleted
}

fn compute_repo_may_have_deleted_tracked_files(context: &WorkspaceContext) -> bool {
    let _sample = crate::perf::sample("git:diff-index");
    // WHY: A native move (WT_RENAMED or INDEX_RENAMED) requires at least one deleted tracked file.
    // Proving zero INDEX_DELETED (in-memory tree-to-index diff) and zero WT_DELETED (one read_dir
    // per unique index parent dir) avoids a full-repo libgit2 status + content re-hash scan.
    let native = context.repository.native_repository();
    let Ok(head) = context.repository.head_commit() else {
        return true;
    };
    let Ok(head_commit) = native.find_commit(head) else {
        return true;
    };
    let Ok(head_tree) = head_commit.tree() else {
        return true;
    };
    let Ok(index) = native.index() else {
        return true;
    };
    if index.has_conflicts() {
        return true;
    }
    let Ok(tree_to_index) = native.diff_tree_to_index(Some(&head_tree), Some(&index), None) else {
        return true;
    };
    if tree_to_index
        .deltas()
        .any(|delta| matches!(delta.status(), git2::Delta::Deleted | git2::Delta::Renamed))
    {
        return true;
    }

    let mut by_dir: HashMap<&str, Vec<(&str, bool)>> = HashMap::new();
    let mut owned_paths = Vec::with_capacity(index.len());
    for entry in index.iter() {
        let Ok(path_str) = std::str::from_utf8(entry.path.as_slice()) else {
            return true;
        };
        if path_str.is_empty() {
            return true;
        }
        let is_gitlink = (entry.mode & 0o170000) == 0o160000;
        owned_paths.push((path_str.to_owned(), is_gitlink));
    }
    for (path_str, is_gitlink) in &owned_paths {
        let (parent, name) = match path_str.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", path_str.as_str()),
        };
        by_dir.entry(parent).or_default().push((name, *is_gitlink));
    }

    for (parent, expected) in by_dir {
        let dir_path = if parent.is_empty() {
            context.repo_root.clone()
        } else {
            context.repo_root.join(parent)
        };
        let Ok(read_dir) = fs::read_dir(&dir_path) else {
            return true;
        };
        let mut present: HashMap<std::ffi::OsString, bool> = HashMap::with_capacity(expected.len());
        for entry_result in read_dir {
            let Ok(entry) = entry_result else {
                return true;
            };
            let Ok(file_type) = entry.file_type() else {
                return true;
            };
            present.insert(entry.file_name(), file_type.is_dir());
        }
        for (name, is_gitlink) in expected {
            // Exact OsStr lookup also returns missing on case-only renames on Windows/macOS.
            let Some(&entry_is_dir) = present.get(std::ffi::OsStr::new(name)) else {
                return true;
            };
            if !is_gitlink && entry_is_dir {
                return true;
            }
        }
    }
    false
}

/// Finds opened files by path, so an assign of many paths does not search every opened file again
/// for each path.
///
/// INVARIANT: The state only gains files, and only through `open_in_default`, while an index is in
/// use.
pub(super) struct OpenedIndex<'a> {
    repo_root: &'a Path,
    by_path: BTreeMap<String, Vec<(String, usize)>>,
    by_move_source: BTreeMap<String, Vec<(String, usize)>>,
}

impl<'a> OpenedIndex<'a> {
    pub(super) fn new(state: &PendingState, repo_root: &'a Path) -> Self {
        let mut index = Self {
            repo_root,
            by_path: BTreeMap::new(),
            by_move_source: BTreeMap::new(),
        };
        for (name, change) in &state.changelists {
            for (position, file) in change.files.iter().enumerate() {
                index.add(name, position, file);
            }
        }
        index
    }

    fn add(&mut self, changelist: &str, position: usize, file: &OpenedFile) {
        self.by_path
            .entry(state_relative_path(self.repo_root, &file.workspace_path))
            .or_default()
            .push((changelist.to_owned(), position));
        if let Some(from) = file.moved_from.as_deref() {
            self.by_move_source
                .entry(normalize_workspace_path(from))
                .or_default()
                .push((changelist.to_owned(), position));
        }
    }

    /// Lists the opened rows of a path in changelist order.
    pub(super) fn rows<'s>(
        &self,
        state: &'s PendingState,
        path: &str,
    ) -> impl Iterator<Item = (&'s String, &'s OpenedFile)> {
        opened_rows(state, self.by_path.get(path))
    }

    /// Lists the opened moves whose source is a path.
    pub(super) fn move_rows<'s>(
        &self,
        state: &'s PendingState,
        source: &str,
    ) -> impl Iterator<Item = (&'s String, &'s OpenedFile)> {
        opened_rows(state, self.by_move_source.get(source))
    }

    /// Returns the changelist, workspace path, and depot path of the first row.
    pub(super) fn entry(
        &self,
        state: &PendingState,
        path: &str,
    ) -> Option<(String, String, String)> {
        self.rows(state, path).next().map(|(name, file)| {
            (
                name.clone(),
                file.workspace_path.clone(),
                file.depot_path.clone(),
            )
        })
    }

    pub(super) fn open_in_default(
        &mut self,
        state: &mut PendingState,
        file: &OpenedFile,
        timestamp: &str,
    ) -> Result<(), CliCommandError> {
        let path = state_relative_path(self.repo_root, &file.workspace_path);
        let failed = |error: crate::workspace_ops::WorkspaceOpError| {
            CliCommandError::Failed(error.to_string())
        };
        if self.by_path.contains_key(&path) {
            return Err(failed(
                crate::workspace_ops::WorkspaceOpError::AlreadyOpened(file.workspace_path.clone()),
            ));
        }
        let change = state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .ok_or_else(|| {
                failed(crate::workspace_ops::WorkspaceOpError::MissingChangelist(
                    DEFAULT_CHANGELIST.to_owned(),
                ))
            })?;
        change.files.push(file.clone());
        change.updated_at = timestamp.to_owned();
        let position = change.files.len() - 1;
        self.add(DEFAULT_CHANGELIST, position, file);
        Ok(())
    }
}

fn opened_rows<'s>(
    state: &'s PendingState,
    rows: Option<&Vec<(String, usize)>>,
) -> impl Iterator<Item = (&'s String, &'s OpenedFile)> {
    let mut rows = rows.cloned().unwrap_or_default();
    rows.sort();
    rows.into_iter().filter_map(|(name, position)| {
        let (name, change) = state.changelists.get_key_value(&name)?;
        Some((name, change.files.get(position)?))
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
