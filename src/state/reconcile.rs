use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use git2::{ObjectType, Oid};

use crate::chunks::drop_assignments;
use crate::git_engine::{
    ChangeKind, GitFileMode, GitIndexEntry, GitRepository, GitRepositoryError, GitTreeEntry,
};
use crate::sidecar::{OpenedFile, PendingState, WorkspaceState};
use crate::workspace::prune_empty_named_changelists;
use crate::workspace_repair::{self, MissingWorkspaceOpenedRepairResult, WorkspaceRepairError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DriftKind {
    None,
    FastForwardAdvanced,
    FastForwardRewound,
    Diverged,
    Initial,
    Unborn,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReconcileReport {
    pub drift: DriftKind,
    pub before: Option<String>,
    pub after: Option<String>,
    pub message: Option<String>,
    pub staged_paths: Vec<String>,
    pub worktree_paths: Vec<String>,
    pub phantom_healed: Vec<String>,
    pub missing_workspace_opened: MissingWorkspaceOpenedRepairResult,
    pub consumed_opened: Vec<String>,
    pub stale_checkout_refreshed: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct PhantomRepairReport {
    pub healed: Vec<String>,
    pub unresolved: Vec<PhantomRepairFailure>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhantomRepairFailure {
    pub path: String,
    pub error: String,
}

#[derive(Debug)]
pub enum ReconcileError {
    Git(GitRepositoryError),
    InvalidEvidence(String),
    WorkspaceRepair(WorkspaceRepairError),
    StaleCheckout { paths: Vec<String> },
}

impl fmt::Display for ReconcileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git(error) => error.fmt(formatter),
            Self::InvalidEvidence(message) => {
                write!(formatter, "invalid reconciliation evidence: {message}")
            }
            Self::WorkspaceRepair(error) => error.fmt(formatter),
            Self::StaleCheckout { paths } => write!(
                formatter,
                "origin worktree has uncommitted changes predating stale checkout marker: {}",
                paths.join(", ")
            ),
        }
    }
}

impl std::error::Error for ReconcileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            Self::WorkspaceRepair(error) => Some(error),
            Self::InvalidEvidence(_) | Self::StaleCheckout { .. } => None,
        }
    }
}

impl From<GitRepositoryError> for ReconcileError {
    fn from(error: GitRepositoryError) -> Self {
        Self::Git(error)
    }
}

impl From<WorkspaceRepairError> for ReconcileError {
    fn from(error: WorkspaceRepairError) -> Self {
        Self::WorkspaceRepair(error)
    }
}

pub fn reconcile(
    repository: &GitRepository,
    pending: &mut PendingState,
    state: &mut WorkspaceState,
    timestamp: &str,
) -> Result<ReconcileReport, ReconcileError> {
    reconcile_inner(repository, pending, state, timestamp, true)
}

pub(crate) fn reconcile_state_only(
    repository: &GitRepository,
    pending: &mut PendingState,
    state: &mut WorkspaceState,
    timestamp: &str,
) -> Result<ReconcileReport, ReconcileError> {
    reconcile_inner(repository, pending, state, timestamp, false)
}

fn reconcile_inner(
    repository: &GitRepository,
    pending: &mut PendingState,
    state: &mut WorkspaceState,
    timestamp: &str,
    observe: bool,
) -> Result<ReconcileReport, ReconcileError> {
    let stale_checkout_refreshed = refresh_stale_checkout(repository, state)?;
    let (drift, before, after, message) = reconcile_head(repository, state, timestamp)?;
    let observation = if observe {
        observe_worktree(repository, false)?
    } else {
        WorktreeObservation {
            staged_paths: Vec::new(),
            worktree_paths: Vec::new(),
            phantom_paths: Vec::new(),
        }
    };
    let (missing_workspace_opened, consumed_opened) =
        reconcile_pending(repository, pending, timestamp)?;

    Ok(ReconcileReport {
        drift,
        before,
        after,
        message,
        staged_paths: observation.staged_paths,
        worktree_paths: observation.worktree_paths,
        phantom_healed: Vec::new(),
        missing_workspace_opened,
        consumed_opened,
        stale_checkout_refreshed,
    })
}

pub(crate) fn reconcile_pending(
    repository: &GitRepository,
    pending: &mut PendingState,
    timestamp: &str,
) -> Result<(MissingWorkspaceOpenedRepairResult, Vec<String>), ReconcileError> {
    let mut phases = crate::perf::Steps::start("reconcile:find-missing-files");
    let (missing, _) = workspace_repair::reconcile_state(pending, repository, timestamp)?;
    phases.next("reconcile:find-submitted-files");
    let consumed = retire_consumed_opened(
        pending,
        repository,
        repository.info().head.as_deref(),
        timestamp,
    )?;
    Ok((missing, consumed))
}

pub fn phantom_dirty_paths(repository: &GitRepository) -> Result<Vec<String>, ReconcileError> {
    Ok(observe_worktree(repository, true)?.phantom_paths)
}

pub(crate) fn phantom_dirty_paths_for_candidates(
    repository: &GitRepository,
    candidate_paths: &[&str],
) -> Result<Vec<String>, ReconcileError> {
    let _sample = crate::perf::sample("status:check-phantom-edits");
    if candidate_paths.is_empty() {
        return Ok(Vec::new());
    }
    let Some(head) = repository.info().head.as_deref() else {
        return Ok(Vec::new());
    };
    let head = parse_commit_id("HEAD", head)?;
    let real_paths = repository.worktree_diff_paths_scoped(head, candidate_paths)?;
    Ok(candidate_paths
        .iter()
        .copied()
        .filter(|path| !real_paths.contains(*path))
        .map(str::to_owned)
        .collect())
}

type HeadReconciliation = (DriftKind, Option<String>, Option<String>, Option<String>);

fn reconcile_head(
    repository: &GitRepository,
    state: &mut WorkspaceState,
    timestamp: &str,
) -> Result<HeadReconciliation, ReconcileError> {
    let before = state.last_known_head.clone();
    let after = repository.info().head.clone();
    if before == after {
        if state.last_reconcile_at.is_none() {
            state.last_reconcile_at = Some(timestamp.to_owned());
        }

        return Ok((DriftKind::None, before, after, None));
    }

    let (drift, message) = match (&before, &after) {
        (None, Some(_)) => (DriftKind::Initial, None),
        (Some(before), Some(after)) => {
            let before_oid = parse_commit_id("lastKnownHEAD", before)?;
            let after_oid = parse_commit_id("HEAD", after)?;
            let (before_ahead, after_ahead) = repository.ahead_behind(before_oid, after_oid)?;
            if before_ahead == 0 {
                (DriftKind::FastForwardAdvanced, None)
            } else if after_ahead == 0 {
                (
                    DriftKind::FastForwardRewound,
                    Some(format!(
                        "soda: HEAD rewound from {} to {}. Opened files may reference a future state. Review with 'sd opened' before submitting.",
                        short_id(before),
                        short_id(after)
                    )),
                )
            } else {
                (
                    DriftKind::Diverged,
                    Some(format!(
                        "soda: HEAD diverged from {} to {} (rewrite or branch switch). Opened-file refs may be stale. Review with 'sd opened' before submitting.",
                        short_id(before),
                        short_id(after)
                    )),
                )
            }
        }
        (Some(before), None) => (
            DriftKind::Unborn,
            Some(format!(
                "soda: HEAD is now unborn (was {}). Workspace opened files are stale.",
                short_id(before)
            )),
        ),
        (None, None) => (DriftKind::Initial, None),
    };

    state.last_known_head = after.clone();
    state.last_reconcile_at = Some(timestamp.to_owned());
    Ok((drift, before, after, message))
}

fn parse_commit_id(label: &str, value: &str) -> Result<Oid, ReconcileError> {
    Oid::from_str(value).map_err(|error| {
        ReconcileError::InvalidEvidence(format!("{label} is not a valid commit id: {error}"))
    })
}

fn short_id(value: &str) -> &str {
    value.get(..7).unwrap_or(value)
}

#[derive(Debug)]
struct WorktreeObservation {
    staged_paths: Vec<String>,
    worktree_paths: Vec<String>,
    phantom_paths: Vec<String>,
}

fn observe_worktree(
    repository: &GitRepository,
    classify_phantoms: bool,
) -> Result<WorktreeObservation, ReconcileError> {
    let entries = if classify_phantoms {
        // Repair must see stale stat data that normal status correctly hides.
        repository.raw_worktree_status()?
    } else {
        repository.worktree_status()?
    };
    let real_paths = if classify_phantoms {
        let candidate_paths = entries
            .iter()
            .filter(|entry| {
                entry.staged.is_empty()
                    && entry.worktree.contains(&ChangeKind::Modified)
                    && !entry.worktree.contains(&ChangeKind::New)
                    && !entry.worktree.contains(&ChangeKind::Deleted)
                    && !entry.worktree.contains(&ChangeKind::Renamed)
                    && !entry.worktree.contains(&ChangeKind::TypeChanged)
            })
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>();
        if candidate_paths.is_empty() {
            None
        } else {
            repository
                .info()
                .head
                .as_deref()
                .map(|head| -> Result<BTreeSet<String>, ReconcileError> {
                    let head = parse_commit_id("HEAD", head)?;
                    let paths = repository.worktree_diff_paths_scoped(head, &candidate_paths)?;
                    Ok(paths)
                })
                .transpose()?
        }
    } else {
        None
    };
    let mut staged_paths = Vec::new();
    let mut worktree_paths = Vec::new();
    let mut phantom_paths = Vec::new();

    for entry in entries {
        if !entry.staged.is_empty() {
            staged_paths.push(entry.path.clone());
        }

        if !entry.worktree.is_empty() {
            worktree_paths.push(entry.path.clone());
        }
        if entry.staged.is_empty()
            && entry.worktree.contains(&ChangeKind::Modified)
            && !entry.worktree.contains(&ChangeKind::New)
            && !entry.worktree.contains(&ChangeKind::Deleted)
            && !entry.worktree.contains(&ChangeKind::Renamed)
            && !entry.worktree.contains(&ChangeKind::TypeChanged)
            && matches!(real_paths.as_ref(), Some(paths) if !paths.contains(&entry.path))
        {
            phantom_paths.push(entry.path);
        }
    }

    Ok(WorktreeObservation {
        staged_paths,
        worktree_paths,
        phantom_paths,
    })
}

#[cfg(test)]
fn heal_phantom_dirty_paths(
    repository: &GitRepository,
    head: Option<&str>,
) -> Result<PhantomRepairReport, ReconcileError> {
    let paths = phantom_dirty_paths(repository)?;
    Ok(heal_phantom_dirty_path_candidates(repository, head, &paths))
}

/// Repairs phantom dirty paths and, when the index was not modified, returns
/// the normalized worktree status computed from the same raw scan so callers
/// avoid a second full worktree status pass.
pub(crate) fn repair_phantom_dirty_paths_and_status(
    repository: &GitRepository,
) -> Result<
    (
        PhantomRepairReport,
        Option<Vec<crate::git_engine::WorktreeEntry>>,
    ),
    ReconcileError,
> {
    let raw_entries = repository.raw_worktree_status_entries()?;
    if raw_entries.is_empty() {
        return Ok((PhantomRepairReport::default(), Some(Vec::new())));
    }
    let staged_mask = git2::Status::INDEX_NEW
        | git2::Status::INDEX_MODIFIED
        | git2::Status::INDEX_DELETED
        | git2::Status::INDEX_RENAMED
        | git2::Status::INDEX_TYPECHANGE;
    let non_modified_wt_mask = git2::Status::WT_NEW
        | git2::Status::WT_DELETED
        | git2::Status::WT_RENAMED
        | git2::Status::WT_TYPECHANGE;
    let candidate_paths = raw_entries
        .iter()
        .filter(|(_, status)| {
            !status.intersects(staged_mask)
                && status.contains(git2::Status::WT_MODIFIED)
                && !status.intersects(non_modified_wt_mask)
        })
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>();
    let phantom_paths = phantom_dirty_paths_for_candidates(repository, &candidate_paths)?;
    let report = heal_phantom_dirty_path_candidates(
        repository,
        repository.info().head.as_deref(),
        &phantom_paths,
    );
    if report.healed.is_empty() && report.unresolved.is_empty() {
        let normalized = repository.normalize_raw_worktree_status(raw_entries, true, false)?;
        Ok((report, Some(normalized)))
    } else {
        Ok((report, None))
    }
}

fn heal_phantom_dirty_path_candidates(
    repository: &GitRepository,
    head: Option<&str>,
    paths: &[String],
) -> PhantomRepairReport {
    if paths.is_empty() {
        return PhantomRepairReport::default();
    }
    let target = match head {
        Some(head) => Oid::from_str(head).ok(),
        None => None,
    };
    let mut report = PhantomRepairReport::default();
    for path in paths {
        let Some(target) = target else {
            report.unresolved.push(PhantomRepairFailure {
                path: path.clone(),
                error: "repository HEAD is not a valid commit id".to_owned(),
            });
            continue;
        };
        match repository.refresh_phantom_path(target, Path::new(path)) {
            Ok(()) => report.healed.push(path.clone()),
            Err(error) => report.unresolved.push(PhantomRepairFailure {
                path: path.clone(),
                error: error.to_string(),
            }),
        }
    }
    report
}

fn refresh_stale_checkout(
    repository: &GitRepository,
    state: &mut WorkspaceState,
) -> Result<bool, ReconcileError> {
    let Some(marker) = state.stale_checkout.as_ref() else {
        return Ok(false);
    };
    let from = parse_commit_id("stale checkout from", &marker.from)?;
    let to = parse_commit_id("stale checkout to", &marker.to)?;
    let head = repository
        .info()
        .head
        .as_deref()
        .map(|value| parse_commit_id("HEAD", value))
        .transpose()?;

    if head != Some(to) {
        state.stale_checkout = None;
        return Ok(false);
    }

    let (paths, needs_reset) = inspect_stale_checkout(repository, from, to)?;
    if !paths.is_empty() {
        return Err(ReconcileError::StaleCheckout { paths });
    }

    if needs_reset {
        repository.reset_hard(to)?;
    }
    state.stale_checkout = None;
    Ok(true)
}

fn inspect_stale_checkout(
    repository: &GitRepository,
    from: Oid,
    to: Oid,
) -> Result<(Vec<String>, bool), ReconcileError> {
    let index_entries = repository.list_index_entries()?;
    let mut index_by_path = BTreeMap::<String, Vec<&GitIndexEntry>>::new();
    for entry in &index_entries {
        index_by_path
            .entry(entry.path.clone())
            .or_default()
            .push(entry);
    }

    let mut paths = BTreeSet::new();
    for commit in [from, to] {
        for entry in repository.list_tree(commit)? {
            if entry.kind == Some(ObjectType::Blob) {
                paths.insert(entry.path);
            }
        }
    }
    paths.extend(index_by_path.keys().cloned());

    let from_entries = tree_entries(repository, from)?;
    let to_entries = tree_entries(repository, to)?;
    let mut mismatches = Vec::new();
    let mut needs_reset = false;
    for path in paths {
        let from_entry = from_entries.get(&path);
        let to_entry = to_entries.get(&path);
        let from_index = index_by_path.get(&path);
        let index_at_to = index_matches_tree(to_entry, from_index);
        if !index_at_to && !index_matches_tree(from_entry, from_index) {
            mismatches.push(path.clone());
            continue;
        }

        let actual_bytes = repository.read_worktree_bytes(Path::new(&path))?;
        let actual_mode = repository.read_worktree_file_mode(Path::new(&path))?;
        let worktree_at_to = worktree_matches_entry(
            repository,
            &path,
            to_entry,
            actual_bytes.as_deref(),
            actual_mode,
        )?;
        let worktree_at_from = if worktree_at_to {
            false
        } else {
            worktree_matches_entry(
                repository,
                &path,
                from_entry,
                actual_bytes.as_deref(),
                actual_mode,
            )?
        };
        if !worktree_at_to && !worktree_at_from {
            mismatches.push(path);
        } else if !index_at_to || !worktree_at_to {
            needs_reset = true;
        }
    }
    Ok((mismatches, needs_reset))
}

fn worktree_matches_entry(
    repository: &GitRepository,
    path: &str,
    entry: Option<&GitTreeEntry>,
    actual_bytes: Option<&[u8]>,
    actual_mode: GitFileMode,
) -> Result<bool, ReconcileError> {
    let expected_mode = entry
        .map(|entry| file_mode_from_tree(entry.mode))
        .unwrap_or(GitFileMode::Missing);
    if expected_mode != actual_mode {
        return Ok(false);
    }
    let expected_bytes = match entry {
        Some(entry) => Some(repository.read_blob_worktree_form(entry.oid, Path::new(path))?),
        None => None,
    };
    Ok(expected_bytes.as_deref() == actual_bytes)
}

fn tree_entries(
    repository: &GitRepository,
    commit: Oid,
) -> Result<BTreeMap<String, GitTreeEntry>, ReconcileError> {
    Ok(repository
        .list_tree(commit)?
        .into_iter()
        .filter(|entry| entry.kind == Some(ObjectType::Blob))
        .map(|entry| (entry.path.clone(), entry))
        .collect())
}

fn index_matches_tree(
    tree_entry: Option<&GitTreeEntry>,
    index_entries: Option<&Vec<&GitIndexEntry>>,
) -> bool {
    let Some(index_entries) = index_entries else {
        return tree_entry.is_none();
    };
    if index_entries.iter().any(|entry| entry.stage != 0) {
        return false;
    }
    let Some(index_entry) = index_entries.first() else {
        return tree_entry.is_none();
    };
    let Some(tree_entry) = tree_entry else {
        return false;
    };
    index_entry.oid == tree_entry.oid && index_entry.mode == tree_entry.mode
}

fn file_mode_from_tree(mode: i32) -> GitFileMode {
    match mode & 0o170000 {
        0o120000 => GitFileMode::Symlink,
        0o100000 if mode & 0o111 != 0 => GitFileMode::Executable,
        0o100000 => GitFileMode::Regular,
        0o040000 => GitFileMode::Directory,
        _ => GitFileMode::Missing,
    }
}

enum RetirementCheck {
    Keep,
    Consumed,
    NeedsWorktreeDiff,
}

fn retire_consumed_opened(
    pending: &mut PendingState,
    repository: &GitRepository,
    head: Option<&str>,
    timestamp: &str,
) -> Result<Vec<String>, ReconcileError> {
    let head = head
        .map(|value| parse_commit_id("HEAD", value))
        .transpose()?;
    let mut checks: Vec<Vec<(Option<String>, RetirementCheck)>> =
        Vec::with_capacity(pending.changelists.len());
    let mut diff_candidates: BTreeSet<String> = BTreeSet::new();

    for changelist in pending.changelists.values() {
        let mut cl_checks = Vec::with_capacity(changelist.files.len());
        for file in &changelist.files {
            let Some(relative) = repository_relative_path(repository, &file.workspace_path) else {
                cl_checks.push((None, RetirementCheck::Keep));
                continue;
            };
            let check = classify_retirement_candidate(repository, head, &relative, file)?;
            if matches!(check, RetirementCheck::NeedsWorktreeDiff) {
                diff_candidates.insert(relative.clone());
            }
            cl_checks.push((Some(relative), check));
        }
        checks.push(cl_checks);
    }

    let dirty_candidates = match (head, diff_candidates.is_empty()) {
        (Some(head), false) => {
            let candidate_refs: Vec<&str> = diff_candidates.iter().map(String::as_str).collect();
            repository.worktree_diff_paths_scoped(head, &candidate_refs)?
        }
        _ => BTreeSet::new(),
    };

    let mut consumed = Vec::new();
    let mut now_changed = false;
    let mut updated_changelists = BTreeSet::new();
    let mut assignments_to_drop = Vec::new();

    for ((cl_name, changelist), cl_checks) in pending.changelists.iter_mut().zip(checks) {
        let files = std::mem::take(&mut changelist.files);
        let mut retained = Vec::with_capacity(files.len());
        for (file, (relative, check)) in files.into_iter().zip(cl_checks) {
            let retired = match (relative, check) {
                (Some(relative), RetirementCheck::Consumed) => Some(relative),
                (Some(relative), RetirementCheck::NeedsWorktreeDiff)
                    if !dirty_candidates.contains(&relative) =>
                {
                    Some(relative)
                }
                _ => None,
            };
            if let Some(relative) = retired {
                consumed.push(relative);
                assignments_to_drop.push((file.depot_path.clone(), cl_name.clone()));
                now_changed = true;
                updated_changelists.insert(cl_name.clone());
            } else {
                retained.push(file);
            }
        }
        changelist.files = retained;
    }

    if now_changed {
        if let Some(ownership) = pending.chunk_ownership.as_mut() {
            for (depot_path, cl_name) in assignments_to_drop {
                drop_assignments(ownership, &depot_path, &cl_name);
            }
            if ownership.is_empty() {
                pending.chunk_ownership = None;
            }
        }
        for name in updated_changelists {
            if let Some(changelist) = pending.changelists.get_mut(&name) {
                changelist.updated_at = timestamp.to_owned();
            }
        }
        prune_empty_named_changelists(pending);
    }
    Ok(consumed)
}

fn classify_retirement_candidate(
    repository: &GitRepository,
    head: Option<Oid>,
    relative: &str,
    file: &OpenedFile,
) -> Result<RetirementCheck, ReconcileError> {
    let Some(head) = head else {
        return Ok(RetirementCheck::Keep);
    };
    let head_blob = repository.lookup_blob_at(head, Path::new(relative))?;
    match file.action.as_str() {
        "delete" | "untrack" => Ok(if head_blob.is_none() {
            RetirementCheck::Consumed
        } else {
            RetirementCheck::Keep
        }),
        "move" => {
            let Some(_head_blob) = head_blob else {
                return Ok(RetirementCheck::Keep);
            };
            if let Some(moved_from) = file.moved_from.as_deref() {
                if repository
                    .lookup_blob_at(head, Path::new(moved_from))?
                    .is_some()
                {
                    return Ok(RetirementCheck::Keep);
                }
            }
            if !matches!(
                repository.read_worktree_file_mode(Path::new(relative))?,
                GitFileMode::Regular | GitFileMode::Executable
            ) {
                return Ok(RetirementCheck::Keep);
            }
            Ok(RetirementCheck::NeedsWorktreeDiff)
        }
        "add" | "edit" => {
            let Some(head_blob) = head_blob else {
                return Ok(RetirementCheck::Keep);
            };
            if !matches!(
                repository.read_worktree_file_mode(Path::new(relative))?,
                GitFileMode::Regular | GitFileMode::Executable
            ) {
                return Ok(RetirementCheck::Keep);
            }
            if file.action == "edit" {
                let Some(have_rev) = parse_blob_revision(&file.have_rev) else {
                    return Ok(RetirementCheck::Keep);
                };
                if have_rev == head || have_rev == head_blob {
                    return Ok(RetirementCheck::Keep);
                }
            }
            // Only retirement candidates need content comparison. Unrelated files may be busy.
            Ok(RetirementCheck::NeedsWorktreeDiff)
        }
        _ => Ok(RetirementCheck::Keep),
    }
}

fn parse_blob_revision(value: &str) -> Option<Oid> {
    if !matches!(value.len(), 40 | 64) || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Oid::from_str(value).ok()
}

fn repository_relative_path(repository: &GitRepository, workspace_path: &str) -> Option<String> {
    let path = Path::new(workspace_path);
    let relative = if path.is_absolute() {
        let worktree = repository.info().worktree.as_deref()?;
        crate::git_engine::rel_repo_path(path, worktree)
    } else {
        workspace_path.replace('\\', "/")
    };
    if relative.is_empty()
        || relative == "."
        || relative.split('/').any(|component| component == "..")
    {
        return None;
    }
    Some(relative)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::{OpenedFile, PENDING_VERSION, STATE_VERSION};
    use crate::test_support::{Required, RequiredErr};
    use crate::workspace::default_pending_state;
    use git2::{Repository, Signature};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fixture(name: &str) -> (std::path::PathBuf, Oid, GitRepository) {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("soda-reconcile-{name}-{id}"));
        if root.exists() {
            fs::remove_dir_all(&root).required("remove previous reconcile fixture");
        }
        fs::create_dir_all(&root).required("create reconcile fixture");
        let repository = Repository::init(&root).required("initialize reconcile fixture");
        let head = commit_file(&repository, "tracked.txt", b"head\n", "initial", None);
        drop(repository);
        let discovered = GitRepository::discover(&root).required("discover reconcile fixture");
        (root, head, discovered)
    }

    fn commit_file(
        repository: &Repository,
        path: &str,
        contents: &[u8],
        message: &str,
        parent: Option<Oid>,
    ) -> Oid {
        fs::write(
            repository
                .workdir()
                .required("reconcile fixture has worktree")
                .join(path),
            contents,
        )
        .required("write reconcile fixture file");
        let mut index = repository.index().required("read reconcile fixture index");
        index
            .add_path(Path::new(path))
            .required("stage reconcile fixture file");
        index.write().required("persist reconcile fixture index");
        let tree_id = index.write_tree().required("write reconcile fixture tree");
        let tree = repository
            .find_tree(tree_id)
            .required("read reconcile fixture tree");
        let signature =
            Signature::now("soda test", "soda-test@example.com").required("create signature");
        let parents = parent.map(|parent| {
            repository
                .find_commit(parent)
                .required("read parent commit")
        });
        let parent_refs = parents.iter().collect::<Vec<_>>();
        let commit = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parent_refs,
            )
            .required("write reconcile fixture commit");
        drop(tree);
        commit
    }

    fn state() -> WorkspaceState {
        WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        }
    }

    #[test]
    fn reconcile_reports_no_phantom_checkout() {
        let (root, _head, repository) = fixture("no-phantom-checkout");
        let mut pending = default_pending_state("seed");
        let mut state = state();

        let report = reconcile(&repository, &mut pending, &mut state, "seed")
            .required("reconcile no phantom checkout");
        assert!(report.phantom_healed.is_empty());
        assert_eq!(
            fs::read(root.join("tracked.txt")).required("read tracked file"),
            b"head\n"
        );
        fs::remove_dir_all(root).required("remove no phantom checkout fixture");
    }

    #[test]
    fn reconcile_heals_selected_phantom_path() {
        let (root, head, repository) = fixture("heal-phantom-index-stat");
        let raw_repository = Repository::open(&root).required("open phantom fixture repository");
        let path = Path::new("tracked.txt");
        let before = fs::read(root.join(path)).required("read fixture bytes before reconcile");
        let selected = vec!["tracked.txt".to_owned()];

        let report =
            heal_phantom_dirty_path_candidates(&repository, Some(&head.to_string()), &selected);

        assert_eq!(report.healed, selected);
        assert!(report.unresolved.is_empty());
        assert_eq!(
            fs::read(root.join(path)).required("read fixture bytes after repair"),
            before,
            "metadata repair must not change worktree bytes"
        );
        let refreshed_index = raw_repository
            .index()
            .required("read refreshed fixture index");
        assert_eq!(
            refreshed_index
                .get_path(path, 0)
                .required("read refreshed fixture entry")
                .id,
            head_blob_id(&repository, head, path)
        );
        assert!(
            phantom_dirty_paths(&repository)
                .required("recheck repaired fixture")
                .is_empty(),
            "reconcile must leave the exact Git path operationally clean"
        );
        let second = heal_phantom_dirty_paths(&repository, Some(&head.to_string()))
            .required("reconcile repaired fixture again");
        assert!(
            second.healed.is_empty(),
            "a repaired phantom must not be reported twice"
        );
        fs::remove_dir_all(root).required("remove phantom reconcile fixture");
    }

    #[test]
    fn reconcile_reports_unresolved_phantom_repair() {
        let (root, head, repository) = fixture("blocked-phantom-index-stat");
        let index_path = root.join(".git").join("index");
        let before_index = fs::read(&index_path).required("read blocked fixture index");
        let lock_path = root.join(".git").join("index.lock");
        fs::write(&lock_path, b"test owns this lock").required("lock phantom fixture index");

        let report = heal_phantom_dirty_path_candidates(
            &repository,
            Some(&head.to_string()),
            &["tracked.txt".to_owned()],
        );

        assert!(report.healed.is_empty());
        assert_eq!(report.unresolved.len(), 1);
        assert_eq!(report.unresolved[0].path, "tracked.txt");
        assert!(
            report.unresolved[0].error.contains("Locked"),
            "unexpected repair failure: {}",
            report.unresolved[0].error
        );
        assert_eq!(
            fs::read(&index_path).required("read blocked fixture index after repair"),
            before_index
        );
        fs::remove_dir_all(root).required("remove blocked phantom fixture");
    }

    fn head_blob_id(repository: &GitRepository, head: Oid, path: &Path) -> Oid {
        repository
            .lookup_blob_at(head, path)
            .required("read fixture HEAD blob")
            .required("fixture HEAD blob must exist")
    }

    fn pending_edit(have_rev: &str) -> PendingState {
        let mut pending = default_pending_state("seed");
        pending
            .changelists
            .get_mut("default")
            .required("default changelist must exist")
            .files
            .push(OpenedFile {
                workspace_path: "tracked.txt".to_owned(),
                depot_path: "//depot/tracked.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: have_rev.to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            });
        assert_eq!(pending.version, PENDING_VERSION);
        pending
    }

    #[test]
    fn reconcile_records_initial_head_and_is_idempotent() {
        let (root, head, repository) = fixture("head-idempotent");
        let mut pending = default_pending_state("seed");
        let mut state = state();

        let first = reconcile(&repository, &mut pending, &mut state, "first")
            .required("reconcile initial head");
        assert_eq!(first.drift, DriftKind::Initial);
        assert_eq!(first.after.as_deref(), Some(head.to_string().as_str()));
        assert_eq!(
            state.last_known_head.as_deref(),
            Some(head.to_string().as_str())
        );

        let snapshot = state.clone();
        let second = reconcile(&repository, &mut pending, &mut state, "second")
            .required("reconcile unchanged head");
        assert_eq!(second.drift, DriftKind::None);
        assert_eq!(state, snapshot);
        fs::remove_dir_all(root).required("remove head idempotence fixture");
    }

    #[test]
    fn reconcile_preserves_real_edit_and_retains_open() {
        let (root, head, repository) = fixture("real-edit");
        fs::write(root.join("tracked.txt"), b"real edit\n").required("write real edit");
        let mut pending = pending_edit(&head.to_string());
        let mut state = state();

        let report = reconcile(&repository, &mut pending, &mut state, "real-edit")
            .required("reconcile real edit");
        assert!(report.consumed_opened.is_empty());
        assert_eq!(
            pending.changelists["default"].files.len(),
            1,
            "real work must remain opened"
        );
        assert_eq!(
            fs::read(root.join("tracked.txt")).required("read preserved real edit"),
            b"real edit\n"
        );
        fs::remove_dir_all(root).required("remove real edit fixture");
    }

    #[test]
    fn reconcile_keeps_real_worktree_edit_without_phantom_classification() {
        let (root, _head, repository) = fixture("real-worktree-edit");
        fs::write(root.join("tracked.txt"), b"changed\n").required("write changed file");
        let mut pending = default_pending_state("seed");
        let mut state = state();

        let report = reconcile(&repository, &mut pending, &mut state, "seed")
            .required("reconcile real worktree edit");
        assert!(report.worktree_paths.contains(&"tracked.txt".to_owned()));
        assert_eq!(
            fs::read(root.join("tracked.txt")).required("read changed file"),
            b"changed\n"
        );
        fs::remove_dir_all(root).required("remove real worktree edit fixture");
    }

    #[test]
    fn reconcile_retires_edit_consumed_by_new_head() {
        let (root, old_head, old_repository) = fixture("consumed-edit");
        drop(old_repository);
        let raw = Repository::open(&root).required("open consumed-edit repository");
        let new_head = commit_file(
            &raw,
            "tracked.txt",
            b"new head\n",
            "advance",
            Some(old_head),
        );
        drop(raw);
        let repository =
            GitRepository::discover(&root).required("rediscover consumed-edit repository");
        let mut pending = pending_edit(&old_head.to_string());
        let mut state = WorkspaceState {
            version: STATE_VERSION,
            last_known_head: Some(old_head.to_string()),
            last_reconcile_at: Some("before".to_owned()),
            stale_checkout: None,
        };

        let report = reconcile(&repository, &mut pending, &mut state, "consumed")
            .required("reconcile consumed edit");
        assert_eq!(report.drift, DriftKind::FastForwardAdvanced);
        assert_eq!(report.consumed_opened, vec!["tracked.txt".to_owned()]);
        assert!(pending.changelists["default"].files.is_empty());
        assert_eq!(state.last_known_head, Some(new_head.to_string()));
        fs::remove_dir_all(root).required("remove consumed-edit fixture");
    }

    #[test]
    fn reconcile_rejects_malformed_stale_checkout_evidence() {
        let (root, _head, repository) = fixture("malformed-stale");
        let mut pending = default_pending_state("seed");
        let mut state = state();
        state.stale_checkout = Some(crate::sidecar::StaleCheckout {
            from: "not-a-commit".to_owned(),
            to: "also-not-a-commit".to_owned(),
        });

        let error = reconcile(&repository, &mut pending, &mut state, "malformed")
            .required_err("malformed stale checkout must fail");
        assert!(matches!(error, ReconcileError::InvalidEvidence(_)));
        fs::remove_dir_all(root).required("remove malformed stale fixture");
    }

    #[test]
    fn stale_refresh_preserves_index_only_addition() {
        let (root, from, _repository) = fixture("index-only-stale");
        let raw = Repository::open(&root).required("open index-only stale repository");
        let to = commit_file(
            &raw,
            "tracked.txt",
            b"second head\n",
            "second head",
            Some(from),
        );
        fs::write(root.join("index-only.txt"), b"unique staged bytes")
            .required("write index-only stale file");
        let mut index = raw.index().required("open index-only stale index");
        index
            .add_path(Path::new("index-only.txt"))
            .required("stage index-only stale file");
        index.write().required("write index-only stale index");
        fs::remove_file(root.join("index-only.txt"))
            .required("remove index-only stale worktree copy");
        let index_bytes =
            fs::read(root.join(".git").join("index")).required("snapshot index-only stale index");
        drop(index);
        drop(raw);

        let repository =
            GitRepository::discover(&root).required("discover index-only stale repository");
        let mut pending = default_pending_state("seed");
        let mut state = state();
        state.stale_checkout = Some(crate::sidecar::StaleCheckout {
            from: from.to_string(),
            to: to.to_string(),
        });
        let error = reconcile(&repository, &mut pending, &mut state, "stale")
            .required_err("index-only stale refresh must refuse");
        let ReconcileError::StaleCheckout { paths } = error else {
            panic!("index-only stale refresh returned wrong error");
        };
        assert!(paths.iter().any(|path| path == "index-only.txt"));
        assert_eq!(
            fs::read(root.join(".git").join("index")).required("read preserved stale index"),
            index_bytes
        );
        assert!(!root.join("index-only.txt").exists());
        fs::remove_dir_all(root).required("remove index-only stale fixture");
    }

    #[test]
    fn stale_refresh_materializes_newly_added_path() {
        let (root, from, _repository) = fixture("incoming-stale");
        let raw = Repository::open(&root).required("open incoming stale repository");
        let second = commit_file(
            &raw,
            "tracked.txt",
            b"second head\n",
            "second head",
            Some(from),
        );
        let mut second_index = raw.index().required("open incoming stale second index");
        second_index
            .add_path(Path::new("tracked.txt"))
            .required("stage incoming stale tracked file");
        second_index
            .write()
            .required("write incoming stale second index");
        drop(second_index);
        let to = commit_file(
            &raw,
            "incoming.txt",
            b"incoming exact bytes\n",
            "incoming file",
            Some(second),
        );
        let mut to_index = raw.index().required("open incoming stale target index");
        to_index
            .add_path(Path::new("incoming.txt"))
            .required("stage incoming stale target file");
        to_index
            .write()
            .required("write incoming stale target index");
        drop(to_index);
        fs::remove_file(root.join("incoming.txt")).required("remove incoming stale worktree copy");
        drop(raw);

        let repository =
            GitRepository::discover(&root).required("discover incoming stale repository");
        let mut pending = default_pending_state("seed");
        let mut state = state();
        state.stale_checkout = Some(crate::sidecar::StaleCheckout {
            from: second.to_string(),
            to: to.to_string(),
        });
        let report = reconcile(&repository, &mut pending, &mut state, "stale")
            .required("refresh stale checkout");
        assert!(report.stale_checkout_refreshed);
        #[cfg(windows)]
        let expected = b"incoming exact bytes\r\n";
        #[cfg(not(windows))]
        let expected = b"incoming exact bytes\n";
        assert_eq!(
            fs::read(root.join("incoming.txt")).required("read materialized incoming file"),
            expected
        );
        assert!(state.stale_checkout.is_none());
        fs::remove_dir_all(root).required("remove incoming stale fixture");
    }

    #[test]
    fn reconcile_compares_literal_pending_paths_and_preserves_new_edits() {
        let (root, first, discovered) = fixture("literal-pending");
        drop(discovered);
        let raw = Repository::open(&root).required("open literal-path repository");
        let before = commit_file(&raw, "[a].txt", b"before\n", "before", Some(first));
        let head = commit_file(&raw, "[a].txt", b"after\n", "after", Some(before));
        fs::write(root.join("a.txt"), b"unrelated\n").required("write glob-shaped sibling");
        fs::write(root.join("[a].txt"), b"new work\n").required("write post-submit edit");
        drop(raw);
        let repository =
            GitRepository::discover(&root).required("discover literal-path repository");
        let mut pending = pending_edit(&before.to_string());
        let file = &mut pending
            .changelists
            .get_mut("default")
            .required("default CL")
            .files[0];
        file.workspace_path = root.join("[a].txt").to_string_lossy().into_owned();
        file.depot_path = "//depot/[a].txt".to_owned();
        let expected = pending.changelists["default"].files.clone();
        let mut state = state();

        reconcile(&repository, &mut pending, &mut state, "changed").required("retain literal edit");
        assert_eq!(pending.changelists["default"].files, expected);
        fs::write(root.join("[a].txt"), b"after\n").required("restore submitted bytes");
        let report = reconcile(&repository, &mut pending, &mut state, "consumed")
            .required("retire literal submitted edit");
        assert_eq!(report.consumed_opened, vec!["[a].txt".to_owned()]);
        assert_eq!(state.last_known_head, Some(head.to_string()));
        drop(repository);
        fs::remove_dir_all(root).required("remove literal-path fixture");
    }

    #[cfg(windows)]
    #[test]
    fn reconcile_retires_submitted_edit_while_unrelated_content_is_busy() {
        use std::os::windows::fs::OpenOptionsExt;

        let (root, before, discovered) = fixture("scoped-busy");
        drop(discovered);
        let raw = Repository::open(&root).required("open scoped-busy repository");
        let head = commit_file(&raw, "tracked.txt", b"submitted\n", "submit", Some(before));
        fs::write(root.join("unrelated.txt"), b"unrelated\n").required("write busy content");
        let busy = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.join("unrelated.txt"))
            .required("hold unrelated content");
        drop(raw);
        let repository = GitRepository::discover(&root).required("discover scoped-busy repository");
        let mut pending = pending_edit(&before.to_string());
        let mut state = state();

        let result = reconcile(&repository, &mut pending, &mut state, "consumed");
        drop(busy);
        drop(repository);
        fs::remove_dir_all(root).required("remove scoped-busy fixture");
        let report = result.required("retire submitted edit without reading unrelated content");
        assert_eq!(report.consumed_opened, vec!["tracked.txt".to_owned()]);
        assert_eq!(state.last_known_head, Some(head.to_string()));
    }

    #[test]
    fn stale_refresh_converges_on_retry_after_reset_succeeded_before_state_write() {
        let (root, from, _repository) = fixture("stale-retry-converge");
        let raw = Repository::open(&root).required("open stale-retry repository");
        let to = commit_file(
            &raw,
            "tracked.txt",
            b"target-head-content\n",
            "target head",
            Some(from),
        );
        let mut to_index = raw.index().required("open target index");
        to_index
            .add_path(Path::new("tracked.txt"))
            .required("stage target file");
        to_index.write().required("write target index");
        drop(to_index);
        drop(raw);

        // Simulate retry after reset_hard(to) already updated worktree and index,
        // but the previous reconcile failed before persisting state.stale_checkout = None.
        let repository = GitRepository::discover(&root).required("discover stale-retry repository");
        let mut pending = default_pending_state("seed");
        let mut state = state();
        state.last_known_head = Some(from.to_string());
        state.stale_checkout = Some(crate::sidecar::StaleCheckout {
            from: from.to_string(),
            to: to.to_string(),
        });

        let report = reconcile(&repository, &mut pending, &mut state, "retry")
            .required("retry reconcile must converge when worktree is already at target");
        assert!(report.stale_checkout_refreshed);
        assert!(state.stale_checkout.is_none());
        assert_eq!(state.last_known_head, Some(to.to_string()));
        drop(repository);
        fs::remove_dir_all(root).required("remove stale-retry fixture");
    }
}
