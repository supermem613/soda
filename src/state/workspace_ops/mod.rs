use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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

pub(crate) mod chunk_carry;
mod ops_impl;
pub use ops_impl::{
    assign_chunk, assign_chunks, assign_file, changelists, chunk_for_file, chunks_for_file,
    create_changelist, delete_changelist, edited_chunk_warnings,
    file_has_visible_chunks_for_changelist, file_has_visible_chunks_for_changelist_from_repository,
    file_visible_for_changelist, file_visible_for_changelist_from_repository, open_file,
    opened_files, remove_reverted_files, remove_submitted_files,
    remove_submitted_files_with_consumed_siblings, reopen_file, require_staged_index,
    reword_changelist, select_revert_targets, select_submit_targets, staged_index,
    staged_opened_files, staged_opened_files_from_repository, unassign_chunk,
    whole_file_fallback_cl,
};
pub(crate) use ops_impl::{
    assign_files_from_source, has_chunk_assignments, has_explicit_chunk_owner, open_files,
};

#[cfg(test)]
mod tests;
