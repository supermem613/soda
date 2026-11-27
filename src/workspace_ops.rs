use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::chunks::{
    change_segments, chunk_signature, chunk_views, drop_assignments, ChunkView, DEFAULT_CL,
};
use crate::git_engine::{
    rel_repo_path, GitErrorDetails, GitIndexEntry, GitRepository, GitRepositoryError,
};
use crate::sidecar::{ChunkAssignment, OpenedFile, PendingState};
use crate::workspace::{
    create_changelist as create_workspace_changelist, drain_changelist, normalize_workspace_path,
    prune_empty_named_changelists, ChangelistError, DEFAULT_CHANGELIST,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceOpError {
    Changelist(ChangelistError),
    TypeScriptOwnershipUnsupported,
    MissingChangelist(String),
    AlreadyOpened(String),
    FileNotOpened(String),
    ConflictingOpenedAliases(String),
    FileNotInSourceChangelist { path: String, source: String },
    AssignRequiresFiles,
    AlreadyInChangelist(String),
    DefaultChangelistCannotBeDeleted,
    ChangelistHasOpenedFiles { name: String, count: usize },
    RevertAllWithExplicitFiles,
    RevertRequiresTargets,
    UnsupportedRevertAction { path: String, action: String },
    SubmitChangelistEmpty(String),
    UnsupportedSubmitAction { path: String, action: String },
    InvalidChunkIndex { index: usize, available: usize },
    ChunkNotAssigned { depot_path: String, index: usize },
    EmptyIndexPath,
    InvalidIndexStage { path: String, stage: i32 },
    DuplicateIndexEntry(String),
    ConflictedIndexPath(String),
    MissingStagedPath(String),
}

impl fmt::Display for WorkspaceOpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changelist(error) => error.fmt(formatter),
            Self::TypeScriptOwnershipUnsupported => formatter.write_str(
                "TypeScript ownership state requires the native ownership semantic port; chunk mutation is not yet supported",
            ),
            Self::MissingChangelist(name) => {
                write!(formatter, "changelist '{name}' does not exist")
            }
            Self::AlreadyOpened(path) => write!(formatter, "file is already opened: {path}"),
            Self::FileNotOpened(path) => write!(formatter, "file is not opened: {path}"),
            Self::ConflictingOpenedAliases(path) => {
                write!(formatter, "conflicting opened aliases for '{path}'")
            }
            Self::FileNotInSourceChangelist { path, source } => {
                write!(
                    formatter,
                    "{path} is not in review source changelist '{source}'"
                )
            }
            Self::AssignRequiresFiles => {
                formatter.write_str("assign requires at least one file path")
            }
            Self::AlreadyInChangelist(name) => {
                write!(formatter, "file is already in changelist '{name}'")
            }
            Self::DefaultChangelistCannotBeDeleted => {
                formatter.write_str("Default change can't be deleted.")
            }
            Self::ChangelistHasOpenedFiles { name, count } => write!(
                formatter,
                "Change {name} has {count} opened file(s) associated with it and can't be deleted."
            ),
            Self::RevertAllWithExplicitFiles => {
                formatter.write_str("-a and file arguments are mutually exclusive")
            }
            Self::RevertRequiresTargets => {
                formatter.write_str("revert requires -a or at least one file path")
            }
            Self::UnsupportedRevertAction { path, action } => {
                write!(
                    formatter,
                    "revert does not support action '{action}' for {path}"
                )
            }
            Self::SubmitChangelistEmpty(name) => {
                write!(formatter, "changelist {name} has no files to submit")
            }
            Self::UnsupportedSubmitAction { path, action } => {
                write!(
                    formatter,
                    "submit does not support action '{action}' for {path}"
                )
            }
            Self::InvalidChunkIndex { index, available } => {
                write!(
                    formatter,
                    "chunk index {index} is out of range; {available} chunks available"
                )
            }
            Self::ChunkNotAssigned { depot_path, index } => {
                write!(formatter, "chunk {index} for {depot_path} is not assigned")
            }
            Self::EmptyIndexPath => formatter.write_str("index path must not be empty"),
            Self::InvalidIndexStage { path, stage } => {
                write!(
                    formatter,
                    "index entry for {path} has invalid stage {stage}"
                )
            }
            Self::DuplicateIndexEntry(path) => {
                write!(
                    formatter,
                    "index contains duplicate stage-zero entry: {path}"
                )
            }
            Self::ConflictedIndexPath(path) => {
                write!(formatter, "index path is conflicted: {path}")
            }
            Self::MissingStagedPath(path) => {
                write!(formatter, "path is not staged in the index: {path}")
            }
        }
    }
}

impl std::error::Error for WorkspaceOpError {}

impl From<ChangelistError> for WorkspaceOpError {
    fn from(error: ChangelistError) -> Self {
        Self::Changelist(error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenedView {
    pub changelist: String,
    pub file: OpenedFile,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevertTarget {
    pub changelist: String,
    pub file: OpenedFile,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevertResult {
    pub target: RevertTarget,
    pub replacement: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SubmitTarget {
    pub changelist: String,
    pub file: OpenedFile,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedIndexView {
    pub staged_paths: Vec<String>,
    pub conflicted_paths: Vec<String>,
}

pub struct ChunkAssignmentRequest<'a> {
    pub depot_path: &'a str,
    pub head: &'a [u8],
    pub work: &'a [u8],
    pub index: usize,
    pub changelist: &'a str,
    pub fallback_cl: &'a str,
    pub timestamp: &'a str,
}

pub fn changelists(state: &PendingState) -> Vec<String> {
    state.changelists.keys().cloned().collect()
}

pub fn create_changelist(
    state: &mut PendingState,
    name: &str,
    description: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    create_workspace_changelist(state, name, description, timestamp).map_err(Into::into)
}

pub fn delete_changelist(state: &mut PendingState, name: &str) -> Result<(), WorkspaceOpError> {
    if name == DEFAULT_CHANGELIST {
        return Err(WorkspaceOpError::DefaultChangelistCannotBeDeleted);
    }

    let Some(changelist) = state.changelists.get(name) else {
        return Err(WorkspaceOpError::MissingChangelist(name.to_owned()));
    };
    if !changelist.files.is_empty() {
        return Err(WorkspaceOpError::ChangelistHasOpenedFiles {
            name: name.to_owned(),
            count: changelist.files.len(),
        });
    }

    drain_changelist(state, name);
    Ok(())
}

pub fn reword_changelist(
    state: &mut PendingState,
    name: &str,
    description: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let changelist = state
        .changelists
        .get_mut(name)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(name.to_owned()))?;
    changelist.description = description.to_owned();
    changelist.updated_at = timestamp.to_owned();
    Ok(())
}

pub fn select_revert_targets(
    state: &PendingState,
    paths: &[String],
    changelist: Option<&str>,
    all: bool,
) -> Result<Vec<RevertTarget>, WorkspaceOpError> {
    if all && !paths.is_empty() {
        return Err(WorkspaceOpError::RevertAllWithExplicitFiles);
    }

    if !all && paths.is_empty() {
        return Err(WorkspaceOpError::RevertRequiresTargets);
    }
    if let Some(changelist) = changelist {
        require_changelist(state, changelist)?;
    }

    let mut targets = Vec::new();
    let mut seen = BTreeSet::new();
    if all {
        for (name, value) in &state.changelists {
            if changelist.is_some_and(|requested| requested != name) {
                continue;
            }
            for file in &value.files {
                targets.push(RevertTarget {
                    changelist: name.clone(),
                    file: file.clone(),
                });
            }
        }
    } else {
        for path in paths {
            let normalized = normalize_workspace_path(path);
            let recursive_prefix = if normalized == "." || normalized == "..." {
                Some("")
            } else {
                normalized.strip_suffix("/...")
            };
            if let Some(prefix) = recursive_prefix {
                for (name, value) in &state.changelists {
                    if changelist.is_some_and(|requested| requested != name) {
                        continue;
                    }
                    for file in &value.files {
                        let file_path = normalize_workspace_path(&file.workspace_path);
                        let moved_from_path =
                            file.moved_from.as_deref().map(normalize_workspace_path);
                        let matches_path = |candidate: &str| {
                            prefix.is_empty()
                                || candidate
                                    .strip_prefix(prefix)
                                    .is_some_and(|suffix| suffix.starts_with('/'))
                        };
                        let matches = matches_path(&file_path)
                            || moved_from_path.as_deref().is_some_and(matches_path);
                        if matches && seen.insert((name.clone(), file_path)) {
                            targets.push(RevertTarget {
                                changelist: name.clone(),
                                file: file.clone(),
                            });
                        }
                    }
                }
                continue;
            }
            let Some((name, file)) = state.changelists.iter().find_map(|(name, value)| {
                if changelist.is_some_and(|requested| requested != name) {
                    return None;
                }
                value.files.iter().find_map(|file| {
                    let matches = normalize_workspace_path(&file.workspace_path) == normalized
                        || file
                            .moved_from
                            .as_deref()
                            .is_some_and(|from| normalize_workspace_path(from) == normalized);
                    matches.then(|| (name.clone(), file.clone()))
                })
            }) else {
                return Err(WorkspaceOpError::FileNotOpened(path.clone()));
            };
            let dedup_key = normalize_workspace_path(&file.workspace_path);
            if !seen.insert((name.clone(), dedup_key)) {
                continue;
            }
            targets.push(RevertTarget {
                changelist: name,
                file,
            });
        }
    }

    for target in &targets {
        if target.file.action != "add"
            && target.file.action != "edit"
            && target.file.action != "delete"
            && target.file.action != "move"
        {
            return Err(WorkspaceOpError::UnsupportedRevertAction {
                path: target.file.workspace_path.clone(),
                action: target.file.action.clone(),
            });
        }
    }
    Ok(targets)
}

pub fn select_submit_targets(
    state: &PendingState,
    changelist: &str,
) -> Result<Vec<SubmitTarget>, WorkspaceOpError> {
    let value = state
        .changelists
        .get(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    if value.files.is_empty() {
        return Err(WorkspaceOpError::SubmitChangelistEmpty(
            changelist.to_owned(),
        ));
    }

    let mut seen_paths = BTreeSet::new();
    let targets = value
        .files
        .iter()
        .filter(|file| seen_paths.insert(normalize_workspace_path(&file.workspace_path)))
        .map(|file| SubmitTarget {
            changelist: changelist.to_owned(),
            file: file.clone(),
        })
        .collect::<Vec<_>>();
    for target in &targets {
        match target.file.action.as_str() {
            "add" | "delete" | "edit" | "move" => {}
            action => {
                return Err(WorkspaceOpError::UnsupportedSubmitAction {
                    path: target.file.workspace_path.clone(),
                    action: action.to_owned(),
                });
            }
        }
    }
    Ok(targets)
}

pub fn remove_submitted_files(
    state: &mut PendingState,
    changelist: &str,
    paths: &[String],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    remove_submitted_files_with_consumed_siblings(state, changelist, paths, &[], timestamp)
}

pub fn remove_submitted_files_with_consumed_siblings(
    state: &mut PendingState,
    changelist: &str,
    paths: &[String],
    consumed_sibling_paths: &[String],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let normalized_paths = paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect::<BTreeSet<_>>();
    let normalized_consumed_sibling_paths = consumed_sibling_paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect::<BTreeSet<_>>();
    let value = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    let before = value.files.len();
    let mut removed_depot_paths = Vec::new();
    value.files.retain(|file| {
        let remove = normalized_paths.contains(&normalize_workspace_path(&file.workspace_path));
        if remove {
            removed_depot_paths.push(file.depot_path.clone());
        }
        !remove
    });
    if before == value.files.len() {
        return Err(WorkspaceOpError::FileNotOpened(
            paths.first().cloned().unwrap_or_default(),
        ));
    }
    value.updated_at = timestamp.to_owned();
    if let Some(ownership) = state.chunk_ownership.as_mut() {
        for depot_path in &removed_depot_paths {
            drop_assignments(ownership, depot_path, changelist);
        }
    }
    if let Some(ownership) = state.ownership.as_mut() {
        for depot_path in &removed_depot_paths {
            ownership.remove(depot_path);
        }
        if ownership.is_empty() {
            state.ownership = None;
        }
    }
    if !normalized_consumed_sibling_paths.is_empty() {
        let mut protected_sibling_files = BTreeSet::new();
        for (name, sibling) in &state.changelists {
            if name == changelist {
                continue;
            }
            for file in &sibling.files {
                let normalized_path = normalize_workspace_path(&file.workspace_path);
                if normalized_consumed_sibling_paths.contains(&normalized_path)
                    && (has_explicit_chunk_owner(state, &file.depot_path, name)
                        || has_explicit_chunk_owner(state, &file.workspace_path, name))
                {
                    protected_sibling_files.insert((
                        name.clone(),
                        normalized_path,
                        normalize_workspace_path(&file.depot_path),
                    ));
                }
            }
        }
        let mut consumed_sibling_depot_paths = Vec::new();
        for (name, sibling) in &mut state.changelists {
            if name == changelist {
                continue;
            }
            let mut removed_from_sibling = false;
            sibling.files.retain(|file| {
                let normalized_path = normalize_workspace_path(&file.workspace_path);
                let protected = protected_sibling_files.contains(&(
                    name.clone(),
                    normalized_path.clone(),
                    normalize_workspace_path(&file.depot_path),
                ));
                let remove =
                    normalized_consumed_sibling_paths.contains(&normalized_path) && !protected;
                if remove {
                    removed_from_sibling = true;
                    consumed_sibling_depot_paths.push((name.clone(), file.depot_path.clone()));
                }
                !remove
            });
            if removed_from_sibling {
                sibling.updated_at = timestamp.to_owned();
            }
        }
        if let Some(ownership) = state.chunk_ownership.as_mut() {
            for (sibling, depot_path) in consumed_sibling_depot_paths {
                drop_assignments(ownership, &depot_path, &sibling);
            }
        }
    }
    if let Some(ownership) = state.chunk_ownership.as_mut() {
        if ownership.is_empty() {
            state.chunk_ownership = None;
        }
    }
    prune_empty_named_changelists(state);
    Ok(())
}

pub fn remove_reverted_files(
    state: &mut PendingState,
    targets: &[RevertTarget],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    for target in targets {
        let Some(changelist) = state.changelists.get_mut(&target.changelist) else {
            return Err(WorkspaceOpError::MissingChangelist(
                target.changelist.clone(),
            ));
        };
        let before = changelist.files.len();
        let normalized = normalize_workspace_path(&target.file.workspace_path);
        changelist
            .files
            .retain(|file| normalize_workspace_path(&file.workspace_path) != normalized);
        if changelist.files.len() == before {
            return Err(WorkspaceOpError::FileNotOpened(
                target.file.workspace_path.clone(),
            ));
        }
        changelist.updated_at = timestamp.to_owned();
    }

    if let Some(ownership) = state.chunk_ownership.as_mut() {
        for target in targets {
            drop_assignments(ownership, &target.file.depot_path, &target.changelist);
        }
        if ownership.is_empty() {
            state.chunk_ownership = None;
        }
    }
    prune_empty_named_changelists(state);
    Ok(())
}

pub fn open_file(
    state: &mut PendingState,
    changelist: &str,
    file: OpenedFile,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    require_changelist(state, changelist)?;
    if file.workspace_path.trim().is_empty() || file.depot_path.trim().is_empty() {
        return Err(WorkspaceOpError::FileNotOpened(file.workspace_path.clone()));
    }
    if find_opened(state, &file.workspace_path).is_some() {
        return Err(WorkspaceOpError::AlreadyOpened(file.workspace_path));
    }

    let changelist_state = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    changelist_state.files.push(file);
    changelist_state.updated_at = timestamp.to_owned();
    Ok(())
}

pub fn opened_files(
    state: &PendingState,
    changelist: Option<&str>,
) -> Result<Vec<OpenedView>, WorkspaceOpError> {
    if let Some(changelist) = changelist {
        require_changelist(state, changelist)?;
    }

    Ok(state
        .changelists
        .iter()
        .filter(|(name, _)| changelist.is_none_or(|requested| requested == name.as_str()))
        .flat_map(|(name, value)| {
            value.files.iter().cloned().map(|file| OpenedView {
                changelist: name.clone(),
                file,
            })
        })
        .collect())
}

pub fn reopen_file(
    state: &mut PendingState,
    workspace_path: &str,
    destination: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    require_changelist(state, destination)?;
    let normalized_path = normalize_workspace_path(workspace_path);
    let source = state.changelists.iter().find_map(|(name, changelist)| {
        changelist
            .files
            .iter()
            .any(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
            .then_some(name.clone())
    });
    let Some(source) = source else {
        return Err(WorkspaceOpError::FileNotOpened(workspace_path.to_owned()));
    };
    if source == destination {
        return Err(WorkspaceOpError::AlreadyInChangelist(source));
    }

    let file = state
        .changelists
        .get_mut(&source)
        .and_then(|changelist| {
            changelist
                .files
                .iter()
                .position(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
                .map(|index| changelist.files.remove(index))
        })
        .ok_or_else(|| WorkspaceOpError::FileNotOpened(workspace_path.to_owned()))?;

    let Some(source_changelist) = state.changelists.get_mut(&source) else {
        return Err(WorkspaceOpError::MissingChangelist(source));
    };
    source_changelist.updated_at = timestamp.to_owned();
    let Some(destination_changelist) = state.changelists.get_mut(destination) else {
        return Err(WorkspaceOpError::MissingChangelist(destination.to_owned()));
    };
    destination_changelist.files.push(file);
    destination_changelist.updated_at = timestamp.to_owned();
    Ok(())
}

pub fn assign_file(
    state: &mut PendingState,
    workspace_path: &str,
    destination: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    assign_file_from_source(state, workspace_path, destination, None, timestamp).map(|_| ())
}

pub(crate) fn has_explicit_chunk_owner(
    state: &PendingState,
    depot_path: &str,
    owner: &str,
) -> bool {
    assignments_for(state, depot_path)
        .iter()
        .any(|assignment| assignment.cl == owner)
        || state.chunk_ownership.as_ref().is_some_and(|ownership| {
            let normalized_path = normalize_workspace_path(depot_path);
            ownership.iter().any(|(path, assignments)| {
                normalize_workspace_path(path) == normalized_path
                    && assignments.iter().any(|assignment| assignment.cl == owner)
            })
        })
}

pub(crate) fn assign_file_from_source(
    state: &mut PendingState,
    workspace_path: &str,
    destination: &str,
    selected_source: Option<&str>,
    timestamp: &str,
) -> Result<bool, WorkspaceOpError> {
    let normalized_path = normalize_workspace_path(workspace_path);
    let source = state.changelists.iter().find_map(|(name, changelist)| {
        if selected_source.is_some_and(|source| source != name) {
            return None;
        }
        changelist
            .files
            .iter()
            .any(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
            .then_some(name.clone())
    });
    let Some(source) = source else {
        return Err(WorkspaceOpError::FileNotOpened(workspace_path.to_owned()));
    };
    let file = state
        .changelists
        .get(&source)
        .and_then(|changelist| {
            changelist
                .files
                .iter()
                .find(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
        })
        .cloned()
        .ok_or_else(|| WorkspaceOpError::FileNotOpened(workspace_path.to_owned()))?;
    let matches_path = |candidate: &OpenedFile| {
        normalize_workspace_path(&candidate.workspace_path) == normalized_path
    };
    for candidate in state
        .changelists
        .values()
        .flat_map(|change| &change.files)
        .filter(|candidate| matches_path(candidate))
    {
        if candidate.action != file.action
            || candidate.file_type != file.file_type
            || candidate.have_rev != file.have_rev
            || normalize_workspace_path(&candidate.depot_path)
                != normalize_workspace_path(&file.depot_path)
        {
            return Err(WorkspaceOpError::ConflictingOpenedAliases(
                workspace_path.to_owned(),
            ));
        }
    }
    // Explicit chunk owners are intentional, not stale whole-file aliases.
    // Moving the selected source retains the existing assign contract.
    let owners = state
        .changelists
        .iter()
        .filter(|(name, change)| {
            change.files.iter().any(|candidate| {
                matches_path(candidate)
                    && (*name == &source
                        || *name == destination
                        || !has_explicit_chunk_owner(state, &candidate.depot_path, name))
            })
        })
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    let rows = owners
        .iter()
        .map(|name| {
            state.changelists[name]
                .files
                .iter()
                .filter(|candidate| matches_path(candidate))
                .count()
        })
        .sum::<usize>();
    if source == destination && rows == 1 {
        return Ok(false);
    }
    if !state.changelists.contains_key(destination) {
        create_workspace_changelist(state, destination, "", timestamp)?;
    }
    let mut selected = state.changelists[destination]
        .files
        .iter()
        .find(|candidate| matches_path(candidate))
        .cloned()
        .unwrap_or(file);
    for name in &owners {
        let change = state
            .changelists
            .get_mut(name)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(name.clone()))?;
        let removed = change
            .files
            .iter()
            .filter(|candidate| matches_path(candidate))
            .map(|candidate| candidate.depot_path.clone())
            .collect::<Vec<_>>();
        change.files.retain(|candidate| !matches_path(candidate));
        change.updated_at = timestamp.to_owned();
        if name != destination {
            if let Some(ownership) = state.chunk_ownership.as_mut() {
                for depot in removed {
                    drop_assignments(ownership, &depot, name);
                }
            }
        }
    }
    if state
        .chunk_ownership
        .as_ref()
        .is_some_and(BTreeMap::is_empty)
    {
        state.chunk_ownership = None;
    }
    selected.auto = Some(false);
    state
        .changelists
        .get_mut(destination)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(destination.to_owned()))?
        .files
        .push(selected);
    state
        .changelists
        .get_mut(destination)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(destination.to_owned()))?
        .updated_at = timestamp.to_owned();
    prune_empty_named_changelists(state);
    Ok(true)
}

pub fn chunks_for_file(
    state: &PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    fallback_cl: &str,
) -> Vec<ChunkView> {
    let assignments = assignments_for(state, depot_path);
    chunk_views(head, work, assignments, fallback_cl)
}

pub fn file_visible_for_changelist(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    head: Option<&[u8]>,
    work: Option<&[u8]>,
) -> bool {
    let assignments = assignments_for(state, &file.depot_path);
    if assignments.is_empty()
        || !matches!(file.action.as_str(), "edit" | "move")
        || file.file_type != "text"
    {
        return true;
    }
    let (Some(head), Some(work)) = (head, work) else {
        return true;
    };
    chunk_views(head, work, assignments, DEFAULT_CL)
        .iter()
        .any(|view| view.cl == changelist)
}

pub fn file_visible_for_changelist_from_repository(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    repository: &GitRepository,
) -> Result<bool, GitRepositoryError> {
    let assignments = assignments_for(state, &file.depot_path);
    if assignments.is_empty()
        || !matches!(file.action.as_str(), "edit" | "move")
        || file.file_type != "text"
    {
        return Ok(true);
    }

    let head_path = repository_relative_path(repository, file.head_workspace_path());
    let work_path = repository_relative_path(repository, &file.workspace_path);
    let Some(head) = repository.read_head_worktree_form(&head_path)? else {
        return Ok(true);
    };
    let Some(work) = repository.read_worktree_bytes(&work_path)? else {
        return Ok(true);
    };
    Ok(file_visible_for_changelist(
        state,
        changelist,
        file,
        Some(&head),
        Some(&work),
    ))
}

pub fn file_has_visible_chunks_for_changelist(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    head: Option<&[u8]>,
    work: Option<&[u8]>,
) -> bool {
    if assignments_for(state, &file.depot_path).is_empty() {
        return false;
    }
    file_visible_for_changelist(state, changelist, file, head, work)
}

pub fn file_has_visible_chunks_for_changelist_from_repository(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    repository: &GitRepository,
) -> Result<bool, GitRepositoryError> {
    if assignments_for(state, &file.depot_path).is_empty() {
        return Ok(false);
    }
    file_visible_for_changelist_from_repository(state, changelist, file, repository)
}

pub fn chunk_for_file(
    state: &PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    index: usize,
    fallback_cl: &str,
) -> Result<ChunkView, WorkspaceOpError> {
    let chunks = chunks_for_file(state, depot_path, head, work, fallback_cl);
    chunks
        .get(index)
        .cloned()
        .ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: chunks.len(),
        })
}

pub fn assign_chunk(
    state: &mut PendingState,
    request: ChunkAssignmentRequest<'_>,
) -> Result<ChunkView, WorkspaceOpError> {
    let ChunkAssignmentRequest {
        depot_path,
        head,
        work,
        index,
        changelist,
        fallback_cl,
        timestamp,
    } = request;
    require_changelist(state, changelist)?;
    let opened = state
        .changelists
        .values()
        .flat_map(|value| &value.files)
        .find(|file| file.depot_path == depot_path)
        .cloned();
    if opened.is_some() {
        require_changelist(state, fallback_cl)?;
    }
    let segments = change_segments(head, work);
    let segment = segments
        .get(index)
        .ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: segments.len(),
        })?;
    let head_start =
        u64::try_from(segment.head_start).map_err(|_| WorkspaceOpError::InvalidChunkIndex {
            index,
            available: segments.len(),
        })?;
    let head_lines = u64::try_from(segment.head_lines.len()).map_err(|_| {
        WorkspaceOpError::InvalidChunkIndex {
            index,
            available: segments.len(),
        }
    })?;
    let assignment = ChunkAssignment {
        head_start,
        head_lines,
        cl: changelist.to_owned(),
        sig: Some(chunk_signature(&segment.head_lines, &segment.new_lines)),
    };

    let ownership = state.chunk_ownership.get_or_insert_with(BTreeMap::new);
    let assignments = ownership.entry(depot_path.to_owned()).or_default();
    assignments.retain(|existing| {
        existing.head_start != assignment.head_start || existing.head_lines != assignment.head_lines
    });
    assignments.push(assignment);
    if let Some(mut file) = opened {
        file.auto = Some(false);
        file.opened_at = timestamp.to_owned();
        // File membership lets submit and revert reach the chunk ownership.
        // Keep the fallback entry for changes not owned by the named changelist.
        for name in [fallback_cl, changelist] {
            let value = state
                .changelists
                .get_mut(name)
                .ok_or_else(|| WorkspaceOpError::MissingChangelist(name.to_owned()))?;
            if !value.files.iter().any(|file| file.depot_path == depot_path) {
                value.files.push(file.clone());
                value.updated_at = timestamp.to_owned();
            }
        }
    }
    let changelist_state = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    changelist_state.updated_at = timestamp.to_owned();

    chunk_views(head, work, assignments_for(state, depot_path), fallback_cl)
        .into_iter()
        .nth(index)
        .ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: segments.len(),
        })
}

pub fn assign_chunks(
    state: &mut PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    changelist: &str,
    fallback_cl: &str,
    timestamp: &str,
) -> Result<usize, WorkspaceOpError> {
    require_changelist(state, changelist)?;
    let count = change_segments(head, work).len();
    for index in 0..count {
        assign_chunk(
            state,
            ChunkAssignmentRequest {
                depot_path,
                head,
                work,
                index,
                changelist,
                fallback_cl,
                timestamp,
            },
        )?;
    }
    Ok(count)
}

pub fn unassign_chunk(
    state: &mut PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    index: usize,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let segments = change_segments(head, work);
    let segment = segments
        .get(index)
        .ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: segments.len(),
        })?;
    let Some(ownership) = state.chunk_ownership.as_mut() else {
        return Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index,
        });
    };
    let Some(assignments) = ownership.get_mut(depot_path) else {
        return Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index,
        });
    };
    let before = assignments.len();
    let affected_changelists = assignments
        .iter()
        .filter(|assignment| {
            usize::try_from(assignment.head_start).ok() == Some(segment.head_start)
                && usize::try_from(assignment.head_lines).ok() == Some(segment.head_lines.len())
        })
        .map(|assignment| assignment.cl.clone())
        .collect::<BTreeSet<_>>();
    assignments.retain(|assignment| {
        usize::try_from(assignment.head_start).ok() != Some(segment.head_start)
            || usize::try_from(assignment.head_lines).ok() != Some(segment.head_lines.len())
    });
    if assignments.len() == before {
        return Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index,
        });
    }
    let remaining_changelists = assignments
        .iter()
        .map(|assignment| assignment.cl.clone())
        .collect::<BTreeSet<_>>();
    if assignments.is_empty() {
        ownership.remove(depot_path);
    }
    if ownership.is_empty() {
        state.chunk_ownership = None;
    }
    let mut removed_file = false;
    for name in affected_changelists {
        if name == DEFAULT_CL || remaining_changelists.contains(&name) {
            continue;
        }
        if let Some(value) = state.changelists.get_mut(&name) {
            let before = value.files.len();
            value.files.retain(|file| file.depot_path != depot_path);
            removed_file |= before != value.files.len();
        }
    }
    update_all_changelists(state, timestamp);
    if removed_file {
        prune_empty_named_changelists(state);
    }
    Ok(())
}

pub fn staged_index(entries: &[GitIndexEntry]) -> Result<StagedIndexView, WorkspaceOpError> {
    let mut stages_by_path: BTreeMap<String, BTreeSet<i32>> = BTreeMap::new();
    for entry in entries {
        if entry.path.is_empty() {
            return Err(WorkspaceOpError::EmptyIndexPath);
        }
        if !(0..=3).contains(&entry.stage) {
            return Err(WorkspaceOpError::InvalidIndexStage {
                path: entry.path.clone(),
                stage: entry.stage,
            });
        }
        let stages = stages_by_path.entry(entry.path.clone()).or_default();
        if entry.stage == 0 && !stages.insert(0) {
            return Err(WorkspaceOpError::DuplicateIndexEntry(entry.path.clone()));
        }
        stages.insert(entry.stage);
    }

    let mut staged_paths = Vec::new();
    let mut conflicted_paths = Vec::new();
    for (path, stages) in stages_by_path {
        if stages.iter().any(|stage| *stage != 0) {
            conflicted_paths.push(path);
        } else {
            staged_paths.push(path);
        }
    }
    Ok(StagedIndexView {
        staged_paths,
        conflicted_paths,
    })
}

pub fn require_staged_index(
    entries: &[GitIndexEntry],
    workspace_path: &str,
) -> Result<(), WorkspaceOpError> {
    let view = staged_index(entries)?;
    let normalized_path = normalize_workspace_path(workspace_path);
    if view
        .conflicted_paths
        .iter()
        .any(|path| normalize_workspace_path(path) == normalized_path)
    {
        return Err(WorkspaceOpError::ConflictedIndexPath(
            workspace_path.to_owned(),
        ));
    }
    if view
        .staged_paths
        .iter()
        .any(|path| normalize_workspace_path(path) == normalized_path)
    {
        return Ok(());
    }
    Err(WorkspaceOpError::MissingStagedPath(
        workspace_path.to_owned(),
    ))
}

pub fn staged_opened_files(
    state: &PendingState,
    entries: &[GitIndexEntry],
    changelist: Option<&str>,
) -> Result<Vec<OpenedView>, WorkspaceOpError> {
    let index = staged_index(entries)?;
    let paths: BTreeSet<String> = index
        .staged_paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect();
    Ok(opened_files(state, changelist)?
        .into_iter()
        .filter(|opened| paths.contains(&normalize_workspace_path(&opened.file.workspace_path)))
        .collect())
}

pub fn staged_opened_files_from_repository(
    state: &PendingState,
    repository: &GitRepository,
    changelist: Option<&str>,
) -> Result<Vec<OpenedView>, GitRepositoryError> {
    let entries = repository
        .worktree_status()?
        .into_iter()
        .filter_map(|entry| {
            let stage = if entry.conflicted {
                1
            } else if !entry.staged.is_empty() {
                0
            } else {
                return None;
            };
            Some(GitIndexEntry {
                path: entry.path,
                oid: git2::Oid::ZERO_SHA1,
                mode: 0,
                stage,
            })
        })
        .collect::<Vec<_>>();

    let opened = opened_files(state, changelist).map_err(|error| {
        GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "WorkspaceOperation".to_owned(),
            message: error.to_string(),
        })
    })?;
    let mut normalized_state = state.clone();
    for changelist_state in normalized_state.changelists.values_mut() {
        for file in &mut changelist_state.files {
            file.workspace_path = repository_relative_path(repository, &file.workspace_path)
                .to_string_lossy()
                .into_owned();
        }
    }
    let normalized_staged =
        staged_opened_files(&normalized_state, &entries, changelist).map_err(|error| {
            GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "WorkspaceOperation".to_owned(),
                message: error.to_string(),
            })
        })?;
    let staged_paths: BTreeSet<String> = normalized_staged
        .into_iter()
        .map(|opened| opened.file.workspace_path)
        .collect();

    Ok(opened
        .into_iter()
        .filter(|opened| {
            let path = repository_relative_path(repository, &opened.file.workspace_path)
                .to_string_lossy()
                .into_owned();
            staged_paths.contains(&path)
        })
        .collect())
}

fn require_changelist(state: &PendingState, name: &str) -> Result<(), WorkspaceOpError> {
    if state.changelists.contains_key(name) {
        Ok(())
    } else {
        Err(WorkspaceOpError::MissingChangelist(name.to_owned()))
    }
}

fn find_opened<'a>(state: &'a PendingState, workspace_path: &str) -> Option<&'a OpenedFile> {
    let normalized_path = normalize_workspace_path(workspace_path);
    state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .find(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
}

fn repository_relative_path(repository: &GitRepository, workspace_path: &str) -> PathBuf {
    let normalized_workspace_path = normalize_workspace_path(workspace_path);
    let workspace_path = Path::new(&normalized_workspace_path);
    let Some(worktree) = repository.info().worktree.as_deref() else {
        return workspace_path.to_path_buf();
    };
    if workspace_path.is_absolute() {
        PathBuf::from(rel_repo_path(workspace_path, worktree))
    } else {
        PathBuf::from(rel_repo_path(&worktree.join(workspace_path), worktree))
    }
}

fn assignments_for<'a>(state: &'a PendingState, depot_path: &str) -> &'a [ChunkAssignment] {
    state
        .chunk_ownership
        .as_ref()
        .and_then(|ownership| ownership.get(depot_path))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn update_all_changelists(state: &mut PendingState, timestamp: &str) {
    for changelist in state.changelists.values_mut() {
        changelist.updated_at = timestamp.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout_form::CheckoutFormError;
    use crate::git_engine::GitRepositoryError;
    use crate::sidecar::PENDING_VERSION;
    use crate::test_support::{Required, RequiredErr};
    use crate::workspace::{default_pending_state, ChangelistNameError, DEFAULT_CHANGELIST};
    use git2::{Repository, Signature};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn revert_directory_selectors_preserve_each_changelist_owner() {
        let mut state = default_pending_state("seed");
        for name in ["feature", "other"] {
            create_changelist(&mut state, name, "", "seed").required("create selector owner");
            state
                .changelists
                .get_mut(name)
                .required("selector owner")
                .files
                .push(OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "seed".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                });
        }
        let targets = select_revert_targets(
            &state,
            &[
                ".".to_owned(),
                "src/...".to_owned(),
                "src/main.rs".to_owned(),
            ],
            None,
            false,
        )
        .required("select each directory owner once");
        assert_eq!(
            targets
                .iter()
                .map(|target| target.changelist.as_str())
                .collect::<Vec<_>>(),
            vec!["feature", "other"]
        );
    }

    struct TestRepository {
        path: PathBuf,
    }

    impl TestRepository {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("system clock is before Unix epoch")
                .as_nanos();
            let path = PathBuf::from("target")
                .join("workspace-ops-tests")
                .join(format!("{name}-{unique}"));
            fs::create_dir_all(&path).required("create workspace ops test repository");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).required("remove workspace ops test repository");
        }
    }

    fn committed_test_repository(name: &str) -> (TestRepository, Repository) {
        let test_repository = TestRepository::new(name);
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let tree_id = repository
            .treebuilder(None)
            .required("create empty tree builder")
            .write()
            .required("write empty tree");
        let tree = repository.find_tree(tree_id).required("find empty tree");
        repository
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .required("create initial commit");
        drop(tree);
        (test_repository, repository)
    }

    fn commit_file(repository: &Repository, path: &str, contents: &[u8]) {
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        let path = Path::new(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(worktree.join(parent)).required("create test file directory");
        }
        fs::write(worktree.join(path), contents).required("write test file");
        let mut index = repository.index().required("read test index");
        index.add_path(path).required("stage test file");
        let tree_id = index.write_tree().required("write test tree");
        index.write().required("write test index");
        let tree = repository.find_tree(tree_id).required("find test tree");
        let parent = repository
            .head()
            .required("read test HEAD")
            .peel_to_commit()
            .required("find test parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "test",
                &tree,
                &[&parent],
            )
            .required("create test commit");
    }

    fn stage_path(repository: &Repository, path: &str) {
        let mut index = repository.index().required("read test index for staging");
        index.add_path(Path::new(path)).required("stage test path");
        index.write().required("write staged test index");
    }

    fn remove_from_index(repository: &Repository, path: &str) {
        let mut index = repository.index().required("read test index for deletion");
        index
            .remove_path(Path::new(path))
            .required("remove test path from index");
        index.write().required("write deletion test index");
    }

    fn add_index_conflict(repository: &Repository, path: &str) {
        let ancestor = repository
            .blob(b"ancestor")
            .required("create ancestor conflict blob");
        let ours = repository
            .blob(b"ours")
            .required("create ours conflict blob");
        let theirs = repository
            .blob(b"theirs")
            .required("create theirs conflict blob");
        let entry = |oid, stage: u16| git2::IndexEntry {
            ctime: git2::IndexTime::new(0, 0),
            mtime: git2::IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
            file_size: 0,
            id: oid,
            flags: stage << 12,
            flags_extended: 0,
            path: path.as_bytes().to_vec(),
        };
        let ancestor = entry(ancestor, 1);
        let ours = entry(ours, 2);
        let theirs = entry(theirs, 3);
        let mut index = repository.index().required("read test index for conflict");
        index.add(&ancestor).required("add ancestor conflict entry");
        index.add(&ours).required("add ours conflict entry");
        index.add(&theirs).required("add theirs conflict entry");
        index.write().required("write conflicted test index");
    }

    fn file(workspace_path: &str, depot_path: &str) -> OpenedFile {
        OpenedFile {
            workspace_path: workspace_path.to_owned(),
            depot_path: depot_path.to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "2026-09-11T00:00:00Z".to_owned(),
            auto: None,
            moved_from: None,
        }
    }

    fn state() -> PendingState {
        let mut state = default_pending_state("initial");
        create_changelist(&mut state, "feature", "Feature", "initial")
            .required("create feature changelist");
        state
    }

    #[test]
    fn submit_targets_deduplicate_case_variant_workspace_paths() {
        let mut state = state();
        let value = state
            .changelists
            .get_mut("feature")
            .required("feature changelist");
        value.files.extend([
            OpenedFile {
                workspace_path: "Cargo.lock".to_owned(),
                depot_path: "//depot/Cargo.lock".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "initial".to_owned(),
                auto: None,
                moved_from: None,
            },
            OpenedFile {
                workspace_path: "cargo.lock".to_owned(),
                depot_path: "//depot/cargo.lock".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "initial".to_owned(),
                auto: None,
                moved_from: None,
            },
        ]);

        let targets =
            select_submit_targets(&state, "feature").required("deduplicate submit targets");
        assert_eq!(
            targets.len(),
            1,
            "case variants of one physical file must submit once"
        );
        assert_eq!(
            targets[0].file.workspace_path, "Cargo.lock",
            "the canonical case variant wins"
        );
    }

    fn assigned_state(changelist: &str) -> PendingState {
        let mut state = state();
        state.chunk_ownership = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: changelist.to_owned(),
                sig: Some(chunk_signature(&[b"a\n".as_slice()], &[b"A\n".as_slice()])),
            }],
        )]));
        state
    }

    fn repository_visibility_state(changelist: &str, depot_path: &str) -> PendingState {
        let mut state = state();
        state.chunk_ownership = Some(BTreeMap::from([(
            depot_path.to_owned(),
            vec![ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: changelist.to_owned(),
                sig: None,
            }],
        )]));
        state
    }

    #[test]
    fn changelist_and_opened_operations_preserve_sidecar_types() {
        let mut state = state();
        assert_eq!(
            changelists(&state),
            vec![DEFAULT_CHANGELIST.to_owned(), "feature".to_owned()]
        );
        open_file(
            &mut state,
            "default",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open file");

        let opened = opened_files(&state, Some("default")).required("list opened files");
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].file.workspace_path, "src/main.rs");
        assert_eq!(state.changelists[DEFAULT_CHANGELIST].updated_at, "opened");
        assert_eq!(state.version, PENDING_VERSION);
    }

    #[test]
    fn open_refuses_missing_changelists_and_duplicate_paths() {
        let mut state = state();
        let opened = file("src/main.rs", "//depot/src/main.rs");
        assert_eq!(
            open_file(&mut state, "missing", opened.clone(), "now"),
            Err(WorkspaceOpError::MissingChangelist("missing".to_owned()))
        );
        open_file(&mut state, "default", opened.clone(), "now").required("open first file");
        assert_eq!(
            open_file(&mut state, "feature", opened, "later"),
            Err(WorkspaceOpError::AlreadyOpened("src/main.rs".to_owned()))
        );
    }

    #[test]
    fn reopen_moves_files_and_refuses_same_or_missing_destinations() {
        let mut state = state();
        open_file(
            &mut state,
            "default",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open file");
        assert_eq!(
            reopen_file(&mut state, "src/main.rs", "missing", "moved"),
            Err(WorkspaceOpError::MissingChangelist("missing".to_owned()))
        );
        assert_eq!(
            reopen_file(&mut state, "src/main.rs", "default", "moved"),
            Err(WorkspaceOpError::AlreadyInChangelist("default".to_owned()))
        );
        reopen_file(&mut state, r"src\main.rs", "feature", "moved").required("reopen file");
        assert!(state.changelists["default"].files.is_empty());
        assert_eq!(
            state.changelists["feature"].files[0].workspace_path,
            "src/main.rs"
        );
        assert_eq!(state.changelists["feature"].updated_at, "moved");
    }

    #[test]
    fn assign_file_creates_target_and_moves_normalized_file() {
        let mut state = state();
        let mut opened = file("src/main.rs", "//depot/src/main.rs");
        opened.auto = Some(true);
        open_file(&mut state, "default", opened, "opened").required("open file");

        assign_file(&mut state, r"src\main.rs", "review", "assigned").required("assign file");

        let review = state
            .changelists
            .get("review")
            .required("review changelist");
        assert_eq!(review.description, "");
        assert_eq!(review.created_at, "assigned");
        assert_eq!(review.updated_at, "assigned");
        assert_eq!(review.files.len(), 1);
        assert_eq!(review.files[0].workspace_path, "src/main.rs");
        assert_eq!(review.files[0].auto, Some(false));
        assert_eq!(state.changelists[DEFAULT_CHANGELIST].updated_at, "assigned");
    }

    #[cfg(windows)]
    #[test]
    fn legacy_alias_assign_transfers_all_physical_file_owners() {
        let (_test_repository, repository) = committed_test_repository("legacy-alias-assign");
        let canonical_path = "src/features/integrations/IntegrationsContent.tsx";
        let legacy_path = "src/features/integrations/integrationscontent.tsx";
        let base_bytes = b"synthetic base content\n";
        commit_file(&repository, canonical_path, base_bytes);
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        let _base_bytes_through_legacy_spelling = fs::read(worktree.join(legacy_path))
            .required("read base bytes through lowercase filesystem spelling");
        let head = repository.head().required("read tracked blob HEAD");
        let commit = head.peel_to_commit().required("find tracked blob commit");
        let tree = commit.tree().required("read tracked blob tree");
        let tracked_blob = tree
            .get_path(Path::new(canonical_path))
            .required("find tracked file blob")
            .id()
            .to_string();

        let mut state = default_pending_state("opened");
        create_changelist(
            &mut state,
            "photon-manual-verified",
            "Verified manually",
            "opened",
        )
        .required("create photon manual verified changelist");

        let mut canonical_file = file(canonical_path, &format!("//depot/{canonical_path}"));
        canonical_file.have_rev = tracked_blob.clone();
        state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .required("default changelist")
            .files
            .push(canonical_file);

        let mut legacy_file = file(legacy_path, &format!("//depot/{legacy_path}"));
        legacy_file.have_rev = tracked_blob;
        state
            .changelists
            .get_mut("photon-manual-verified")
            .required("photon manual verified changelist")
            .files
            .push(legacy_file);

        assign_file(
            &mut state,
            canonical_path,
            "imessage-owner-controls-verified",
            "assigned",
        )
        .required("assign canonical file");

        let owners = state
            .changelists
            .iter()
            .filter(|(_, changelist)| {
                changelist.files.iter().any(|opened| {
                    opened.workspace_path == canonical_path || opened.workspace_path == legacy_path
                })
            })
            .map(|(name, _)| name.clone())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            owners,
            BTreeSet::from(["imessage-owner-controls-verified".to_owned()]),
            "legacy physical file must have one whole-file owner"
        );
    }

    #[test]
    fn assign_file_same_changelist_is_a_no_op() {
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open file");
        let before = state.clone();

        assign_file(&mut state, r"src\main.rs", "feature", "ignored")
            .required("assign already placed file");

        assert_eq!(state, before);
    }

    #[test]
    fn assign_aliases_already_targeted_converges_to_one_manual_owner() {
        let mut state = state();
        create_changelist(&mut state, "target", "", "opened").required("create target");
        open_file(
            &mut state,
            "target",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open target");
        create_changelist(&mut state, "legacy", "", "opened").required("create legacy owner");
        state.changelists["legacy"]
            .files
            .push(file(r"src\main.rs", "//depot/src/main.rs"));

        assign_file(&mut state, "src/main.rs", "target", "assigned").required("assign aliases");
        let rows = state
            .changelists
            .iter()
            .flat_map(|(name, change)| {
                change
                    .files
                    .iter()
                    .map(move |file| (name.clone(), file.clone()))
            })
            .collect::<Vec<_>>();
        let mut expected = file("src/main.rs", "//depot/src/main.rs");
        expected.auto = Some(false);
        assert_eq!(rows, vec![("target".to_owned(), expected)]);
    }

    #[test]
    fn assign_aliases_preserves_other_explicit_chunk_owner() {
        let mut state = state();
        let opened = file("src/main.rs", "//depot/src/main.rs");
        open_file(&mut state, DEFAULT_CHANGELIST, opened.clone(), "opened")
            .required("open default");
        create_changelist(&mut state, "legacy", "", "opened").required("create legacy owner");
        state.changelists["legacy"]
            .files
            .push(file(r"src\main.rs", "//depot/src/main.rs"));
        create_changelist(&mut state, "partial", "", "opened").required("create partial owner");
        state.changelists["partial"].files.push(opened.clone());
        let assignments = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "partial".to_owned(),
                sig: None,
            }],
        )]));
        state.chunk_ownership = assignments.clone();

        assign_file(&mut state, "src/main.rs", "target", "assigned").required("assign aliases");
        let owners = state
            .changelists
            .iter()
            .filter(|(_, change)| !change.files.is_empty())
            .map(|(name, _)| name.clone())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            (
                owners,
                state.chunk_ownership,
                state.changelists["partial"].files.clone()
            ),
            (
                BTreeSet::from(["partial".to_owned(), "target".to_owned()]),
                assignments,
                vec![opened]
            ),
        );
    }

    #[test]
    fn assign_aliases_conflicting_metadata_reports_error_and_preserves_state() {
        let mut state = state();
        open_file(
            &mut state,
            DEFAULT_CHANGELIST,
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open default");
        create_changelist(&mut state, "legacy", "", "opened").required("create legacy owner");
        let mut legacy = file(r"src\main.rs", "//depot/src/main.rs");
        legacy.have_rev = "different-base".to_owned();
        state.changelists["legacy"].files.push(legacy);
        let before = state.clone();

        let result = assign_file(&mut state, "src/main.rs", "target", "assigned")
            .map_err(|error| error.to_string());
        // Conflicting base metadata must be reported before ownership is changed.
        assert_eq!(
            (result, state),
            (
                Err("conflicting opened aliases for 'src/main.rs'".to_owned()),
                before
            ),
        );
    }

    #[test]
    fn assign_file_cleans_source_assignments_and_empty_named_source() {
        let mut state = state();
        let mut opened = file("src/main.rs", "//depot/src/main.rs");
        opened.auto = Some(true);
        open_file(&mut state, "feature", opened, "opened").required("open file");
        state.chunk_ownership = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            vec![
                ChunkAssignment {
                    head_start: 0,
                    head_lines: 1,
                    cl: "feature".to_owned(),
                    sig: None,
                },
                ChunkAssignment {
                    head_start: 1,
                    head_lines: 1,
                    cl: DEFAULT_CHANGELIST.to_owned(),
                    sig: None,
                },
            ],
        )]));

        assign_file(&mut state, "src/main.rs", DEFAULT_CHANGELIST, "assigned")
            .required("assign file");

        assert_eq!(
            state.changelists.keys().cloned().collect::<Vec<_>>(),
            vec![DEFAULT_CHANGELIST.to_owned()]
        );
        assert_eq!(state.changelists[DEFAULT_CHANGELIST].files.len(), 1);
        assert_eq!(
            state.changelists[DEFAULT_CHANGELIST].files[0].auto,
            Some(false)
        );
        assert_eq!(
            state
                .chunk_ownership
                .as_ref()
                .required("remaining assignments")["//depot/src/main.rs"]
                .iter()
                .map(|assignment| assignment.cl.as_str())
                .collect::<Vec<_>>(),
            vec![DEFAULT_CHANGELIST]
        );
    }

    #[test]
    fn assign_file_missing_preserves_state() {
        let state_before = state();
        let mut state = state_before.clone();

        assert_eq!(
            assign_file(&mut state, "src/missing.rs", "review", "rejected"),
            Err(WorkspaceOpError::FileNotOpened("src/missing.rs".to_owned()))
        );
        assert_eq!(state, state_before);
    }

    #[test]
    fn chunks_assignments_and_refusals_use_existing_chunk_semantics() {
        let mut state = state();
        let head = b"a\nb\nc\n";
        let work = b"A\nb\nC\n";
        let depot_path = "//depot/src/main.rs";
        let chunks = chunks_for_file(&state, depot_path, head, work, DEFAULT_CHANGELIST);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].cl, DEFAULT_CHANGELIST);
        assert_eq!(
            chunk_for_file(&state, depot_path, head, work, 2, DEFAULT_CHANGELIST),
            Err(WorkspaceOpError::InvalidChunkIndex {
                index: 2,
                available: 2
            })
        );

        let assigned = assign_chunk(
            &mut state,
            ChunkAssignmentRequest {
                depot_path,
                head,
                work,
                index: 0,
                changelist: "feature",
                fallback_cl: DEFAULT_CHANGELIST,
                timestamp: "assigned",
            },
        )
        .required("assign first chunk");
        assert_eq!(assigned.cl, "feature");
        assert_eq!(
            state.chunk_ownership.as_ref().required("ownership")[depot_path].len(),
            1
        );
        assert_eq!(
            chunks_for_file(&state, depot_path, head, work, DEFAULT_CHANGELIST)[0].cl,
            "feature"
        );

        assert_eq!(
            unassign_chunk(&mut state, depot_path, head, work, 1, "unassigned"),
            Err(WorkspaceOpError::ChunkNotAssigned {
                depot_path: depot_path.to_owned(),
                index: 1
            })
        );
        unassign_chunk(&mut state, depot_path, head, work, 0, "unassigned")
            .required("unassign first chunk");
        assert_eq!(state.chunk_ownership, None);

        assert_eq!(
            assign_chunks(
                &mut state,
                depot_path,
                head,
                work,
                "feature",
                DEFAULT_CHANGELIST,
                "all-assigned",
            ),
            Ok(2)
        );
        assert!(
            chunks_for_file(&state, depot_path, head, work, DEFAULT_CHANGELIST)
                .iter()
                .all(|chunk| chunk.cl == "feature")
        );
    }

    #[test]
    fn file_visibility_preserves_unassigned_and_non_text_defaults() {
        let state = state();
        let unassigned = file("src/main.rs", "//depot/src/main.rs");
        assert!(file_visible_for_changelist(
            &state,
            "feature",
            &unassigned,
            Some(b"a\n"),
            Some(b"A\n")
        ));
        assert!(!file_has_visible_chunks_for_changelist(
            &state,
            "feature",
            &unassigned,
            Some(b"a\n"),
            Some(b"A\n")
        ));

        let mut binary = file("src/main.rs", "//depot/src/main.rs");
        binary.file_type = "binary".to_owned();
        let state = assigned_state("feature");
        assert!(file_visible_for_changelist(
            &state,
            "feature",
            &binary,
            Some(b"a\n"),
            Some(b"A\n")
        ));
        assert!(file_has_visible_chunks_for_changelist(
            &state,
            "feature",
            &binary,
            Some(b"a\n"),
            Some(b"A\n")
        ));
    }

    #[test]
    fn file_visibility_treats_missing_bytes_as_visible() {
        let state = assigned_state("feature");
        let opened = file("src/main.rs", "//depot/src/main.rs");
        assert!(file_visible_for_changelist(
            &state,
            "feature",
            &opened,
            None,
            Some(b"A\n")
        ));
        assert!(file_has_visible_chunks_for_changelist(
            &state,
            "feature",
            &opened,
            Some(b"a\n"),
            None
        ));
    }

    #[test]
    fn file_visibility_matches_requested_chunk_owner() {
        let state = assigned_state("feature");
        let opened = file("src/main.rs", "//depot/src/main.rs");
        assert!(file_visible_for_changelist(
            &state,
            "feature",
            &opened,
            Some(b"a\n"),
            Some(b"A\n")
        ));
        assert!(file_has_visible_chunks_for_changelist(
            &state,
            "feature",
            &opened,
            Some(b"a\n"),
            Some(b"A\n")
        ));
        assert!(!file_visible_for_changelist(
            &state,
            "default",
            &opened,
            Some(b"a\n"),
            Some(b"A\n")
        ));
        assert!(!file_has_visible_chunks_for_changelist(
            &state,
            "default",
            &opened,
            Some(b"a\n"),
            Some(b"A\n")
        ));
    }

    #[test]
    fn file_visible_for_changelist_from_repository_matches_owned_and_non_owned_changelists() {
        let (test_repository, repository) =
            committed_test_repository("visibility-owned-and-non-owned");
        commit_file(&repository, "src/main.rs", b"a\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::write(worktree.join("src/main.rs"), b"A\n").required("write changed worktree file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let state = repository_visibility_state("feature", "//depot/src/main.rs");
        let opened = file("src/main.rs", "//depot/src/main.rs");

        assert!(file_visible_for_changelist_from_repository(
            &state,
            "feature",
            &opened,
            &discovered
        )
        .required("read owned visibility"));
        assert!(file_has_visible_chunks_for_changelist_from_repository(
            &state,
            "feature",
            &opened,
            &discovered
        )
        .required("read owned chunk visibility"));
        assert!(!file_visible_for_changelist_from_repository(
            &state,
            DEFAULT_CHANGELIST,
            &opened,
            &discovered
        )
        .required("read non-owned visibility"));
    }

    #[test]
    fn file_visible_for_changelist_from_repository_treats_missing_bytes_as_visible() {
        let (missing_head_repository, missing_head_git) =
            committed_test_repository("visibility-missing-head");
        let missing_head = GitRepository::discover(missing_head_repository.path())
            .required("discover missing HEAD repository");
        let missing_head_state = repository_visibility_state("feature", "//depot/missing.txt");
        let missing_head_file = file("missing.txt", "//depot/missing.txt");
        assert!(file_visible_for_changelist_from_repository(
            &missing_head_state,
            "feature",
            &missing_head_file,
            &missing_head
        )
        .required("read missing HEAD visibility"));
        drop(missing_head_git);

        let (missing_worktree_repository, missing_worktree_git) =
            committed_test_repository("visibility-missing-worktree");
        commit_file(&missing_worktree_git, "tracked.txt", b"stored\n");
        let worktree = missing_worktree_git
            .workdir()
            .required("test repository has a worktree");
        fs::remove_file(worktree.join("tracked.txt")).required("remove missing worktree file");
        let missing_worktree = GitRepository::discover(missing_worktree_repository.path())
            .required("discover missing worktree repository");
        let missing_worktree_state = repository_visibility_state("feature", "//depot/tracked.txt");
        let missing_worktree_file = file("tracked.txt", "//depot/tracked.txt");
        assert!(file_visible_for_changelist_from_repository(
            &missing_worktree_state,
            "feature",
            &missing_worktree_file,
            &missing_worktree
        )
        .required("read missing worktree visibility"));
    }

    #[test]
    fn file_visible_for_changelist_from_repository_compares_checkout_form_eol_bytes() {
        let (test_repository, repository) = committed_test_repository("visibility-checkout-form");
        commit_file(&repository, "tracked.txt", b"first\nsecond\n");
        commit_file(&repository, ".gitattributes", b"tracked.txt eol=crlf\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::write(worktree.join("tracked.txt"), b"first\r\nsecond\r\n")
            .required("write CRLF worktree file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let state = repository_visibility_state("feature", "//depot/tracked.txt");
        let opened = file("tracked.txt", "//depot/tracked.txt");

        assert!(!file_visible_for_changelist_from_repository(
            &state,
            "feature",
            &opened,
            &discovered
        )
        .required("compare checkout-form bytes"));
    }

    #[test]
    fn file_visible_for_changelist_from_repository_compares_configured_filter_bytes() {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        for process in [false, true] {
            let (test_repository, repository) =
                committed_test_repository("visibility-configured-filter");
            let mut config = repository
                .config()
                .required("read config")
                .open_level(git2::ConfigLevel::Local)
                .required("open repository-local config");
            config
                .set_bool("core.autocrlf", false)
                .required("disable automatic EOL conversion");
            config
                .set_str(
                    "filter.lfs.process",
                    &if process {
                        format!("node \"{}\" process", script.display())
                    } else {
                        String::new()
                    },
                )
                .required("override ambient process driver");
            config
                .set_str(
                    "filter.lfs.clean",
                    &format!("node \"{}\" clean", script.display()),
                )
                .required("configure owned clean driver");
            config
                .set_str(
                    "filter.lfs.smudge",
                    &format!("node \"{}\" smudge", script.display()),
                )
                .required("configure owned smudge driver");
            config
                .set_bool("filter.lfs.required", true)
                .required("require owned driver");
            commit_file(&repository, "tracked.txt", b"stored\n");
            commit_file(
                &repository,
                ".gitattributes",
                b"tracked.txt -text filter=lfs\n",
            );
            let worktree = repository.workdir().required("test worktree");
            let discovered = GitRepository::discover(test_repository.path()).required("discover");
            let state = repository_visibility_state("feature", "//depot/tracked.txt");
            let opened = file("tracked.txt", "//depot/tracked.txt");
            for (work, visible) in [
                (b"WORK:stored\n".as_slice(), false),
                (b"WORK:changed\n".as_slice(), true),
            ] {
                fs::write(worktree.join("tracked.txt"), work).required("write filtered worktree");
                let snapshot = || {
                    (
                        fs::read(worktree.join("tracked.txt")).required("read worktree"),
                        fs::read(worktree.join(".gitattributes")).required("read attributes"),
                        fs::read(repository.path().join("index")).required("read index"),
                        fs::read(repository.path().join("config")).required("read config"),
                        repository.head().required("read HEAD").target(),
                        serde_json::to_vec(&state).required("read pending state"),
                    )
                };
                let before = snapshot();
                assert_eq!(
                    discovered
                        .read_head_worktree_form("tracked.txt")
                        .required("smudge HEAD"),
                    Some(b"WORK:stored\n".to_vec())
                );
                assert_eq!(
                    file_visible_for_changelist_from_repository(
                        &state,
                        "feature",
                        &opened,
                        &discovered
                    )
                    .required("read configured-filter visibility"),
                    visible
                );
                assert_eq!(
                    file_has_visible_chunks_for_changelist_from_repository(
                        &state,
                        "feature",
                        &opened,
                        &discovered
                    )
                    .required("read configured-filter chunk visibility"),
                    visible
                );
                assert_eq!(snapshot(), before);
            }
        }
    }

    #[test]
    fn file_visible_for_changelist_from_repository_preserves_optional_unconfigured_filter_bytes() {
        let (test_repository, repository) = committed_test_repository("visibility-optional-filter");
        let mut config = repository
            .config()
            .required("read config")
            .open_level(git2::ConfigLevel::Local)
            .required("open repository-local config");
        config
            .set_bool("core.autocrlf", false)
            .required("disable automatic EOL conversion");
        for key in [
            "filter.lfs.process",
            "filter.lfs.clean",
            "filter.lfs.smudge",
        ] {
            config.set_str(key, "").required("override ambient driver");
        }
        config
            .set_bool("filter.lfs.required", false)
            .required("make unconfigured driver optional");
        commit_file(&repository, "tracked.txt", b"stored\n");
        commit_file(
            &repository,
            ".gitattributes",
            b"tracked.txt -text filter=lfs\n",
        );
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let state = repository_visibility_state("feature", "//depot/tracked.txt");
        let opened = file("tracked.txt", "//depot/tracked.txt");
        let worktree = repository.workdir().required("test worktree");
        for (work, visible) in [
            (b"stored\n".as_slice(), false),
            (b"changed\n".as_slice(), true),
        ] {
            fs::write(worktree.join("tracked.txt"), work).required("write unfiltered worktree");
            let snapshot = || {
                (
                    fs::read(worktree.join("tracked.txt")).required("read worktree"),
                    fs::read(worktree.join(".gitattributes")).required("read attributes"),
                    fs::read(repository.path().join("index")).required("read index"),
                    fs::read(repository.path().join("config")).required("read config"),
                    repository.head().required("read HEAD").target(),
                    serde_json::to_vec(&state).required("read pending state"),
                )
            };
            let before = snapshot();
            assert_eq!(
                discovered
                    .read_head_worktree_form("tracked.txt")
                    .required("read unfiltered HEAD"),
                Some(b"stored\n".to_vec())
            );
            assert_eq!(
                file_visible_for_changelist_from_repository(
                    &state,
                    "feature",
                    &opened,
                    &discovered
                )
                .required("read optional-filter visibility"),
                visible
            );
            assert_eq!(
                file_has_visible_chunks_for_changelist_from_repository(
                    &state,
                    "feature",
                    &opened,
                    &discovered
                )
                .required("read optional-filter chunk visibility"),
                visible
            );
            assert_eq!(snapshot(), before);
        }
    }

    #[test]
    fn file_visible_for_changelist_from_repository_propagates_required_filter_failures() {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        for (command, reason) in [
            (String::new(), "no filter command is configured"),
            (
                format!("node \"{}\" fail", script.display()),
                "exit 23: owned required filter failed",
            ),
        ] {
            let (test_repository, repository) =
                committed_test_repository("visibility-required-filter");
            let mut config = repository
                .config()
                .required("read config")
                .open_level(git2::ConfigLevel::Local)
                .required("open repository-local config");
            config
                .set_bool("core.autocrlf", false)
                .required("disable automatic EOL conversion");
            for key in ["filter.lfs.process", "filter.lfs.clean"] {
                config.set_str(key, "").required("override ambient driver");
            }
            config
                .set_str("filter.lfs.smudge", &command)
                .required("configure required smudge");
            config
                .set_bool("filter.lfs.required", true)
                .required("require driver");
            commit_file(&repository, "tracked.txt", b"stored\n");
            commit_file(
                &repository,
                ".gitattributes",
                b"tracked.txt -text filter=lfs\n",
            );
            let discovered = GitRepository::discover(test_repository.path()).required("discover");
            let state = repository_visibility_state("feature", "//depot/tracked.txt");
            let opened = file("tracked.txt", "//depot/tracked.txt");
            let snapshot = || {
                (
                    fs::read(test_repository.path().join("tracked.txt")).required("read worktree"),
                    fs::read(test_repository.path().join(".gitattributes"))
                        .required("read attributes"),
                    fs::read(repository.path().join("index")).required("read index"),
                    fs::read(repository.path().join("config")).required("read config"),
                    repository.head().required("read HEAD").target(),
                    serde_json::to_vec(&state).required("read pending state"),
                )
            };
            let before = snapshot();
            for result in [
                file_visible_for_changelist_from_repository(
                    &state,
                    "feature",
                    &opened,
                    &discovered,
                ),
                file_has_visible_chunks_for_changelist_from_repository(
                    &state,
                    "feature",
                    &opened,
                    &discovered,
                ),
            ] {
                let error = result.required_err("propagate required smudge failure");
                assert!(matches!(
                    error,
                    GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed {
                        filter, operation, reason: actual
                    }) if filter == "lfs" && operation == "smudge" && actual == reason
                ));
            }
            assert_eq!(snapshot(), before);
        }
    }

    #[test]
    fn staged_index_reports_normal_and_conflicted_paths_and_refuses_invalid_use() {
        let entries = vec![
            GitIndexEntry {
                path: "src/main.rs".to_owned(),
                oid: git2::Oid::ZERO_SHA1,
                mode: 0o100644,
                stage: 0,
            },
            GitIndexEntry {
                path: "src/conflict.rs".to_owned(),
                oid: git2::Oid::ZERO_SHA1,
                mode: 0o100644,
                stage: 1,
            },
            GitIndexEntry {
                path: "src/conflict.rs".to_owned(),
                oid: git2::Oid::ZERO_SHA1,
                mode: 0o100644,
                stage: 2,
            },
        ];
        let view = staged_index(&entries).required("summarize index");
        assert_eq!(view.staged_paths, vec!["src/main.rs"]);
        assert_eq!(view.conflicted_paths, vec!["src/conflict.rs"]);
        require_staged_index(&entries, r"src\main.rs").required("staged path");
        assert_eq!(
            require_staged_index(&entries, "src/conflict.rs"),
            Err(WorkspaceOpError::ConflictedIndexPath(
                "src/conflict.rs".to_owned()
            ))
        );
        assert_eq!(
            require_staged_index(&entries, "src/missing.rs"),
            Err(WorkspaceOpError::MissingStagedPath(
                "src/missing.rs".to_owned()
            ))
        );
        assert_eq!(
            staged_index(&[GitIndexEntry {
                path: "src/invalid.rs".to_owned(),
                oid: git2::Oid::ZERO_SHA1,
                mode: 0,
                stage: 4,
            }]),
            Err(WorkspaceOpError::InvalidIndexStage {
                path: "src/invalid.rs".to_owned(),
                stage: 4
            })
        );
    }

    #[test]
    fn staged_opened_files_filters_opened_views_by_stage_zero_entries() {
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open file");
        open_file(
            &mut state,
            "feature",
            file("src/other.rs", "//depot/src/other.rs"),
            "opened",
        )
        .required("open second file");
        let entries = vec![GitIndexEntry {
            path: "src/main.rs".to_owned(),
            oid: git2::Oid::ZERO_SHA1,
            mode: 0o100644,
            stage: 0,
        }];

        let staged =
            staged_opened_files(&state, &entries, Some("feature")).required("list staged files");
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].file.workspace_path, "src/main.rs");
    }

    #[test]
    fn repository_staged_opened_files_includes_staged_modification() {
        let (test_repository, repository) = committed_test_repository("staged-modification");
        commit_file(&repository, "src/main.rs", b"head\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::write(worktree.join("src/main.rs"), b"staged\n").required("write staged modification");
        stage_path(&repository, "src/main.rs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open staged modification");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list staged modification");
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].file.workspace_path, "src/main.rs");
    }

    #[test]
    fn repository_staged_opened_files_includes_staged_add() {
        let (test_repository, repository) = committed_test_repository("staged-add");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::create_dir_all(worktree.join("src")).required("create staged add directory");
        fs::write(worktree.join("src/added.rs"), b"added\n").required("write staged add");
        stage_path(&repository, "src/added.rs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/added.rs", "//depot/src/added.rs"),
            "opened",
        )
        .required("open staged add");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list staged add");
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].file.workspace_path, "src/added.rs");
    }

    #[test]
    fn repository_staged_opened_files_includes_staged_deletion() {
        let (test_repository, repository) = committed_test_repository("staged-deletion");
        commit_file(&repository, "src/deleted.rs", b"deleted\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::remove_file(worktree.join("src/deleted.rs")).required("remove staged deletion");
        remove_from_index(&repository, "src/deleted.rs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/deleted.rs", "//depot/src/deleted.rs"),
            "opened",
        )
        .required("open staged deletion");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list staged deletion");
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].file.workspace_path, "src/deleted.rs");
    }

    #[test]
    fn repository_staged_opened_files_excludes_unstaged_only_change() {
        let (test_repository, repository) = committed_test_repository("unstaged-only");
        commit_file(&repository, "src/main.rs", b"head\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::write(worktree.join("src/main.rs"), b"unstaged\n").required("write unstaged change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open unstaged change");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list unstaged-only change");
        assert!(staged.is_empty());
    }

    #[test]
    fn repository_staged_opened_files_excludes_unchanged_index_entry() {
        let (test_repository, repository) = committed_test_repository("unchanged-index");
        commit_file(&repository, "src/main.rs", b"head\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open unchanged index entry");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list unchanged index entry");
        assert!(staged.is_empty());
    }

    #[test]
    fn repository_staged_opened_files_excludes_conflicted_path() {
        let (test_repository, repository) = committed_test_repository("conflicted-path");
        commit_file(&repository, "src/conflict.rs", b"base\n");
        add_index_conflict(&repository, "src/conflict.rs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file("src/conflict.rs", "//depot/src/conflict.rs"),
            "opened",
        )
        .required("open conflicted path");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list conflicted path");
        assert!(staged.is_empty());
    }

    #[test]
    fn repository_staged_opened_files_filters_changelist() {
        let (test_repository, repository) = committed_test_repository("changelist-filter");
        commit_file(&repository, "src/main.rs", b"head\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::write(worktree.join("src/main.rs"), b"staged\n")
            .required("write changelist filter change");
        stage_path(&repository, "src/main.rs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let mut state = state();
        open_file(
            &mut state,
            "default",
            file("src/main.rs", "//depot/src/main.rs"),
            "opened",
        )
        .required("open default file");
        open_file(
            &mut state,
            "feature",
            file("src/other.rs", "//depot/src/other.rs"),
            "opened",
        )
        .required("open feature file");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("filter staged changelist");
        assert!(staged.is_empty());
        let staged = staged_opened_files_from_repository(&state, &discovered, Some("default"))
            .required("filter default changelist");
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].changelist, "default");
    }

    #[test]
    fn repository_staged_opened_files_normalizes_absolute_workspace_path() {
        let (test_repository, repository) = committed_test_repository("absolute-path");
        commit_file(&repository, "src/main.rs", b"head\n");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree");
        fs::write(worktree.join("src/main.rs"), b"staged\n").required("write absolute-path change");
        stage_path(&repository, "src/main.rs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let absolute_path = worktree.join("src/main.rs").to_string_lossy().into_owned();
        let mut state = state();
        open_file(
            &mut state,
            "feature",
            file(&absolute_path, "//depot/src/main.rs"),
            "opened",
        )
        .required("open absolute-path file");

        let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
            .required("list absolute-path file");
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].file.workspace_path, absolute_path);
    }

    #[test]
    fn changelist_creation_refuses_invalid_names() {
        let mut state = state();
        assert_eq!(
            create_changelist(&mut state, "feature/fix", "bad", "now"),
            Err(WorkspaceOpError::Changelist(ChangelistError::InvalidName(
                ChangelistNameError::PathLike
            )))
        );
    }
}
