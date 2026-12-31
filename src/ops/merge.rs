use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::conflicts::{self, CarriedConflict, SideRef};
use crate::git_engine::{GitMergeConflict, GitMergeResult, GitRepository, GitSignature};
use crate::locks::{self, GuardedError};
use crate::resolution_cache::{self, ResolutionCacheEntry};
use crate::sidecar;
use crate::stream::{self, StreamsState, DEFAULT_STREAM, STREAMS_SCHEMA_VERSION};
pub use crate::transaction_markers::MergeTransaction;
use crate::transaction_markers::{
    read_merge_transaction, validate_merge_conflict_store, validate_merge_restart_transaction,
    validate_merge_transaction_graph, MERGE_TRANSACTION_RESOLUTION_VERSION,
    MERGE_TRANSACTION_VERSION, STREAM_REF_PREFIX,
};
use crate::workspace::DEFAULT_CHANGELIST;
use crate::workspace_init::WorkspaceContext;
use crate::workspace_paths::WorkspacePaths;

pub(crate) mod rebase;
mod unreadable;

#[derive(Debug)]
pub enum MergeError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for MergeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for MergeError {}

impl From<crate::git_engine::GitRepositoryError> for MergeError {
    fn from(error: crate::git_engine::GitRepositoryError) -> Self {
        Self::Failed(error.to_string())
    }
}

fn guarded_merge_context(requested_root: &Path) -> Result<(WorkspaceContext, String), MergeError> {
    crate::snapshot::assert_native_ownership_before_context(requested_root)
        .map_err(MergeError::Failed)?;
    let timestamp = timestamp_now()?;
    let context = crate::workspace_init::cli_workspace_for_transaction_recovery(
        requested_root,
        timestamp.clone(),
    )
    .map_err(|error| MergeError::Failed(error.to_string()))?;
    Ok((context, timestamp))
}

/// Closes a conflict whose records cannot be read. Returns `None` if they are readable.
pub(crate) fn abort_unreadable(requested_root: &Path) -> Result<Option<Value>, MergeError> {
    let (context, _) = guarded_merge_context(requested_root)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    run_locked(&context, || unreadable::abort(&context, &paths))
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, MergeError> {
    run_with_repository(args, requested_root, None)
}

pub(crate) fn run_with_repository(
    args: &[String],
    requested_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<Value, MergeError> {
    match discovered_repository.as_ref() {
        Some(repository) => crate::snapshot::assert_native_ownership_for_repository(repository),
        None => crate::snapshot::assert_native_ownership_before_context(requested_root),
    }
    .map_err(MergeError::Failed)?;
    let mode = parse_mode(args)?;
    let timestamp = timestamp_now()?;
    let context = match discovered_repository {
        Some(repository) => {
            crate::workspace_init::cli_workspace_from_repository(repository, timestamp.clone())
        }
        None => crate::workspace_init::cli_workspace_for_transaction_recovery(
            requested_root,
            timestamp.clone(),
        ),
    }
    .map_err(|error| MergeError::Failed(error.to_string()))?;
    match mode {
        MergeMode::Start { source, force } => {
            run_locked(&context, || start_locked(&context, &source, force))
        }
        MergeMode::Ancestry {
            source,
            preview,
            reason,
        } => run_locked(&context, || {
            ancestry_locked(&context, &source, preview, reason.as_deref(), &timestamp)
        }),
        MergeMode::Continue => run_locked(&context, || finish_merge_locked(&context, None)),
        MergeMode::Abort => run_locked(&context, || abort_merge_locked(&context, None)),
    }
}

pub fn run_continue_guarded(
    requested_root: &Path,
    expected_transaction_id: &str,
) -> Result<Value, MergeError> {
    let (context, _) = guarded_merge_context(requested_root)?;
    run_locked(&context, || {
        finish_merge_locked(&context, Some(expected_transaction_id))
    })
}

pub fn run_abort_guarded(
    requested_root: &Path,
    expected_transaction_id: &str,
) -> Result<Value, MergeError> {
    let (context, _) = guarded_merge_context(requested_root)?;
    run_locked(&context, || {
        abort_merge_locked(&context, Some(expected_transaction_id))
    })
}

fn ancestry_locked(
    context: &WorkspaceContext,
    source: &str,
    preview: bool,
    reason: Option<&str>,
    timestamp: &str,
) -> Result<Value, MergeError> {
    let _sample = crate::perf::sample("merge:ancestry");
    let reason = reason
        .map(str::trim)
        .filter(|candidate| !candidate.is_empty());
    if !preview && reason.is_none() {
        return Err(MergeError::Invalid(
            "merge ancestry requires -d <text> (or pass -n to preview)".to_owned(),
        ));
    }
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let unsubmit_path = paths.unsubmit_transaction_path(&context.worktree);
    if unsubmit_path.exists() {
        match crate::transaction_markers::validate_unsubmit_restart_transaction(
            &context.repository,
            &unsubmit_path,
        )
        .map_err(MergeError::Failed)?
        {
            crate::transaction_markers::UnsubmitTransactionState::Active => {
                return Err(MergeError::Failed(
                    "an unsubmit transaction is in progress; resume it before recording ancestry"
                        .to_owned(),
                ));
            }
            crate::transaction_markers::UnsubmitTransactionState::Complete
            | crate::transaction_markers::UnsubmitTransactionState::Missing => {}
        }
    }
    assert_no_active_merge(context)?;
    let pending = context
        .store
        .read(timestamp.to_owned())
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let opened = pending
        .changelists
        .values()
        .map(|changelist| changelist.files.len())
        .sum::<usize>();
    if opened > 0 {
        return Err(MergeError::Failed(format!(
            "{opened} opened file(s) block merge ancestry"
        )));
    }
    refuse_worktree_changes(context, None, "merge ancestry")?;

    let (remote, branch) = source.split_once('/').ok_or_else(|| {
        MergeError::Invalid(
            "merge ancestry source must be a qualified remote branch such as origin/main"
                .to_owned(),
        )
    })?;
    if remote.is_empty() || branch.is_empty() {
        return Err(MergeError::Invalid(
            "merge ancestry source must be a qualified remote branch such as origin/main"
                .to_owned(),
        ));
    }

    let target = stream::submit_target(context, timestamp)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let current = context
        .repository
        .head_commit()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let other = context
        .repository
        .fetch_branch_tracking(remote, branch)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .ok_or_else(|| MergeError::Failed(format!("remote branch {source} does not exist")))?;
    let tree = context
        .repository
        .commit_tree_id(current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let already_integrated = context
        .repository
        .is_ancestor(other, current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let stream_name = target.named_stream.as_deref().unwrap_or(DEFAULT_STREAM);
    let mut output = json!({
        "op": "merge-ancestry",
        "status": if preview { "preview" } else if already_integrated { "already-integrated" } else { "pending" },
        "dryRun": preview,
        "stream": stream_name,
        "source": source,
        "remote": remote,
        "branch": branch,
        "targetRef": target.reference,
        "mine": current.to_string(),
        "other": other.to_string(),
        "tree": tree.to_string(),
        "parents": [current.to_string(), other.to_string()],
        "alreadyIntegrated": already_integrated,
        "commit": Value::Null,
        "recoveryRef": Value::Null,
    });
    if preview || already_integrated {
        return Ok(output);
    }

    context
        .repository
        .require_commit_allowed()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let reason = reason.ok_or_else(|| {
        MergeError::Invalid("merge ancestry requires -d <text> (or pass -n to preview)".to_owned())
    })?;
    let signature = configured_signature(context)?;
    let commit = context
        .repository
        .commit_object(
            tree,
            &[current, other],
            &format!("sd merge ancestry {source}: {reason}"),
            &signature,
            &signature,
        )
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let committed_tree = context
        .repository
        .commit_tree_id(commit)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if committed_tree != tree {
        return Err(MergeError::Failed(format!(
            "merge ancestry created tree {committed_tree}, expected {tree}"
        )));
    }

    let recovery_ref = format!("refs/sd/recovery/merge-ancestry/{timestamp}-{commit}");
    let recovery_path = ancestry_recovery_path(context, stream_name, timestamp)?;
    output["status"] = json!("prepared");
    output["commit"] = json!(commit.to_string());
    output["recoveryRef"] = json!(recovery_ref);
    output["recoveryPath"] = json!(recovery_path);
    output["reason"] = json!(reason);
    output["createdAt"] = json!(timestamp);
    sidecar::write_json_atomic(&recovery_path, &output)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    context
        .repository
        .update_reference_no_deref(&recovery_ref, current, None)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    context
        .repository
        .update_reference_cas(&target.reference, commit, Some(current))
        .map_err(|error| {
            MergeError::Failed(format!(
                "merge ancestry could not update {}: {error}; recovery ref {recovery_ref} preserves {current}",
                target.reference
            ))
        })?;

    if let Some(name) = target.named_stream.as_deref() {
        if let Err(error) = stream::record_submitted_head(context, timestamp, name, current, commit)
        {
            let rollback = context
                .repository
                .update_reference_cas(&target.reference, current, Some(commit))
                .map(|_| String::new())
                .unwrap_or_else(|rollback_error| {
                    format!("; restoring {} failed: {rollback_error}", target.reference)
                });
            return Err(MergeError::Failed(format!(
                "merge ancestry could not record stream {name}: {error}{rollback}; recovery ref {recovery_ref} preserves {current}"
            )));
        }
    }

    output["status"] = json!("completed");
    Ok(output)
}

fn ancestry_recovery_path(
    context: &WorkspaceContext,
    stream_name: &str,
    timestamp: &str,
) -> Result<PathBuf, MergeError> {
    let root = context
        .profile_dir
        .as_ref()
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .clone()
        .unwrap_or_else(|| context.store.workspace_root().join("recovery"));
    let safe_name = stream_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    Ok(root
        .join("merge-ancestry-recovery")
        .join(format!("merge-ancestry-{safe_name}-{timestamp}.json")))
}

pub fn inspect_active_transaction(
    workspace_dir: &Path,
    worktree: &str,
) -> Result<Option<MergeTransaction>, MergeError> {
    let paths = WorkspacePaths::new(workspace_dir);
    read_transaction(&paths.merge_transaction_path(worktree))
}

pub(crate) fn accept_dependent_resolution(
    repository: &GitRepository,
    paths: &WorkspacePaths,
    worktree: &str,
    relative: &str,
    store: &conflicts::CarriedConflictStore,
) -> Result<bool, MergeError> {
    let path = paths.merge_transaction_path(worktree);
    let Some(mut transaction) = read_transaction(&path)? else {
        return Ok(false);
    };
    validate_transaction_state(repository, &transaction, store)?;
    if transaction.touched_paths.is_empty() {
        transaction.touched_paths = union_changed_paths(
            repository,
            parse_oid(&transaction.base, "merge base")?,
            parse_oid(&transaction.mine_commit, "merge commit of mine")?,
            parse_oid(&transaction.other_commit, "merge commit of other")?,
        )?;
    }
    if !transaction
        .touched_paths
        .iter()
        .any(|path| path == relative)
        && !transaction
            .conflict_paths
            .iter()
            .any(|path| path == relative)
    {
        return Ok(false);
    }
    validate_resolution_mode(repository, relative)?;
    if repository
        .read_worktree_bytes(Path::new(relative))
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .as_deref()
        .is_some_and(conflicts::contains_conflict_marker)
    {
        return Err(MergeError::Failed(format!(
            "conflict markers remain in {relative}; edit them before resolving"
        )));
    }
    if !transaction
        .accepted_paths()
        .iter()
        .any(|path| path == relative)
    {
        transaction.resolution_paths.push(relative.to_owned());
        transaction.resolution_paths.sort();
        transaction.version = MERGE_TRANSACTION_RESOLUTION_VERSION;
        sidecar::write_json_atomic(&path, &transaction)
            .map_err(|error| MergeError::Failed(error.to_string()))?;
    }
    Ok(true)
}

fn validate_resolution_mode(repository: &GitRepository, relative: &str) -> Result<(), MergeError> {
    if let Some(entry) = repository
        .list_index_entries()?
        .into_iter()
        .find(|entry| entry.path == relative && entry.stage == 0)
    {
        if !matches!(entry.mode, 0o100644 | 0o100755) {
            return Err(MergeError::Failed(format!(
                "unsupported merge resolution mode {:o} at {relative}; preserve the path and resolve its file type before retrying",
                entry.mode
            )));
        }
    }
    let root = repository.info().worktree.as_deref().ok_or_else(|| {
        MergeError::Failed("merge resolution requires a non-bare repository".to_owned())
    })?;
    match fs::symlink_metadata(root.join(relative)) {
        Ok(metadata) if !metadata.file_type().is_file() => Err(MergeError::Failed(format!(
            "unsupported merge resolution file type at {relative}; only regular files and deletions are supported"
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(MergeError::Failed(format!(
            "could not inspect merge resolution {relative}: {error}"
        ))),
    }
}

pub fn assert_no_active_merge(context: &WorkspaceContext) -> Result<(), MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    if transaction_path.exists() {
        let _ = read_transaction(&transaction_path)?;
        return Err(MergeError::Failed(
            "a stream merge is in progress; resolve it or run 'sd merge abort'".to_owned(),
        ));
    }
    let staged = context
        .repository
        .list_index_entries()
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| (1..=3).contains(&entry.stage))
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if !staged.is_empty() {
        return Err(MergeError::Failed(format!(
            "unresolved merge index stages remain for {}",
            staged.join(", ")
        )));
    }
    Ok(())
}

pub fn continue_from_submit(context: &WorkspaceContext) -> Result<Value, MergeError> {
    run_locked(context, || finish_merge_locked(context, None))
}

pub struct SidequestRefreshInput<'a> {
    pub sidequest_path: &'a Path,
    pub name: &'a str,
    pub stream_ref: &'a str,
    pub current: Oid,
    pub other: Oid,
    pub base: Oid,
    pub partial_tree: Oid,
    pub conflict_list: &'a [GitMergeConflict],
}

pub fn record_sidequest_refresh(input: SidequestRefreshInput<'_>) -> Result<(), MergeError> {
    let SidequestRefreshInput {
        sidequest_path,
        name,
        stream_ref,
        current,
        other,
        base,
        partial_tree,
        conflict_list,
    } = input;
    let timestamp = timestamp_now()?;
    let context = crate::workspace_init::cli_workspace(sidequest_path, timestamp.clone())
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    if transaction_path.exists() {
        return Err(MergeError::Failed(
            "a merge transaction is already in progress".to_owned(),
        ));
    }
    let records = conflict_list
        .iter()
        .map(|conflict| {
            conflict_record(
                conflict,
                SideRef {
                    r#ref: current.to_string(),
                    name: name.to_owned(),
                    kind: "commit".to_owned(),
                    location: "local".to_owned(),
                    commit: current.to_string(),
                    extra: BTreeMap::new(),
                },
                SideRef {
                    r#ref: other.to_string(),
                    name: "origin".to_owned(),
                    kind: "commit".to_owned(),
                    location: "local".to_owned(),
                    commit: other.to_string(),
                    extra: BTreeMap::new(),
                },
                String::new(),
                "sidequest-refresh",
                &timestamp,
            )
        })
        .collect::<Result<Vec<_>, MergeError>>()?;
    conflicts::write_conflict_store(&paths.conflicts_path(&context.worktree), records)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let transaction = MergeTransaction {
        replay: None,
        version: MERGE_TRANSACTION_VERSION,
        id: Uuid::new_v4().to_string(),
        origin: "sidequest-refresh".to_owned(),
        mine_commit: current.to_string(),
        other_commit: other.to_string(),
        base: base.to_string(),
        partial_tree: partial_tree.to_string(),
        conflict_paths: conflict_list
            .iter()
            .map(|conflict| conflict.path.clone())
            .collect(),
        resolution_paths: Vec::new(),
        target_ref: stream_ref.to_owned(),
        source_stream: None,
        touched_paths: Vec::new(),
        created_at: timestamp.clone(),
        sidequest_name: Some(name.to_owned()),
        publish_remote: None,
    };
    sidecar::write_json_atomic(&transaction_path, &transaction)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    for conflict in conflict_list {
        materialize_write(
            &context.repo_root,
            &conflict.path,
            Some(&conflict.marker_bytes),
            conflict.mine.mode.or(conflict.other.mode),
        )?;
    }
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (mut stored, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if existed {
        for record in &mut stored.conflicts {
            record.view_flushed = Some(true);
        }
        conflicts::write_conflict_store(&conflict_path, stored.conflicts)
            .map_err(|error| MergeError::Failed(error.to_string()))?;
    }
    Ok(())
}

pub fn validate_restart_transaction(
    repository: &GitRepository,
    workspace_root: &Path,
    worktree: &str,
) -> Result<(), MergeError> {
    validate_merge_restart_transaction(repository, workspace_root, worktree)
        .map_err(MergeError::Failed)
}

fn complete_sidequest_refresh_after_merge(
    home_dir: &Path,
    name: &str,
    base_sha: &str,
) -> Result<(), MergeError> {
    let registry = crate::sidequest_registry::read_global_sidequests(home_dir)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let entry = registry
        .sidequests
        .get(name)
        .cloned()
        .ok_or_else(|| MergeError::Failed(format!("no such sidequest {name}")))?;
    stream::record_refreshed_sidequest(
        Path::new(&entry.repo_root),
        Path::new(&entry.path),
        &entry.stream,
    )
    .map_err(|error| MergeError::Failed(error.to_string()))?;
    crate::sidequest_registry::mutate_global_sidequests(home_dir, |registry| {
        if let Some(current) = registry.sidequests.get_mut(name) {
            if current.same_instance(&entry) {
                current.base_sha = base_sha.to_owned();
            }
        }
    })
    .map_err(|error| MergeError::Failed(error.to_string()))?;
    Ok(())
}

fn run_locked<T, F>(context: &WorkspaceContext, operation: F) -> Result<T, MergeError>
where
    F: FnOnce() -> Result<T, MergeError>,
{
    match locks::run_guarded(
        context.store.lock_path(),
        locks::LockOptions::default(),
        operation,
    ) {
        Ok(value) => Ok(value),
        Err(GuardedError::Operation(error)) => Err(error),
        Err(error) => Err(MergeError::Failed(error.to_string())),
    }
}

fn refuse_worktree_changes(
    context: &WorkspaceContext,
    other: Option<Oid>,
    operation: &str,
) -> Result<(), MergeError> {
    let changes = context
        .repository
        .changes_blocking_update(other)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if changes.is_empty() {
        return Ok(());
    }
    Err(MergeError::Failed(format!(
        "dirty worktree blocks {operation}: {}",
        changes.join(", ")
    )))
}

fn start_locked(
    context: &WorkspaceContext,
    source: &str,
    force: bool,
) -> Result<Value, MergeError> {
    let _sample = crate::perf::sample("merge:start");
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    if transaction_path.exists() {
        let _ = read_transaction(&transaction_path)?;
        return Err(MergeError::Failed(
            "a stream merge is already in progress; finalize it before starting another".to_owned(),
        ));
    }
    let unsubmit_path = paths.unsubmit_transaction_path(&context.worktree);
    if unsubmit_path.exists() {
        match crate::transaction_markers::validate_unsubmit_restart_transaction(
            &context.repository,
            &unsubmit_path,
        )
        .map_err(MergeError::Failed)?
        {
            crate::transaction_markers::UnsubmitTransactionState::Active => {
                return Err(MergeError::Failed(
                    "an unsubmit transaction is in progress; resume it before starting a merge"
                        .to_owned(),
                ));
            }
            crate::transaction_markers::UnsubmitTransactionState::Complete
            | crate::transaction_markers::UnsubmitTransactionState::Missing => {}
        }
    }
    assert_no_active_merge(context)?;
    if !force {
        let timestamp = timestamp_now()?;
        let pending = context
            .store
            .read(timestamp)
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        let opened = pending
            .changelists
            .values()
            .map(|changelist| changelist.files.len())
            .sum::<usize>();
        if opened > 0 {
            return Err(MergeError::Failed(format!(
                "{opened} opened file(s) block named stream merge"
            )));
        }
        refuse_worktree_changes(context, None, "named stream merge")?;
    }

    let streams = read_streams(&paths)?;
    let current = streams
        .current
        .get(&context.worktree)
        .ok_or_else(|| MergeError::Failed("stream state has no current worktree".to_owned()))?;
    if current == DEFAULT_STREAM {
        return Err(MergeError::Failed(
            "'sd merge <stream>' merges into a named stream; switch to a named stream first"
                .to_owned(),
        ));
    }
    if source == current {
        return Err(MergeError::Invalid(format!(
            "cannot merge stream {source} into itself"
        )));
    }
    let source_entry = streams
        .streams
        .get(source)
        .ok_or_else(|| MergeError::Invalid(format!("unknown stream {source}")))?;
    if source_entry.name != source && !source_entry.name.is_empty() {
        return Err(MergeError::Failed(format!(
            "stream metadata name does not match {source}"
        )));
    }

    let mine_ref = format!("{STREAM_REF_PREFIX}{current}");
    let source_ref = if source == DEFAULT_STREAM {
        let branch = streams.default_branch.as_deref().ok_or_else(|| {
            MergeError::Failed("the default stream has no recorded local branch".to_owned())
        })?;
        format!("refs/heads/{branch}")
    } else {
        format!("{STREAM_REF_PREFIX}{source}")
    };
    let current_target = direct_reference_target(&context.repository, &mine_ref, current)?;
    let source_target = direct_reference_target(&context.repository, &source_ref, source)?;
    let head = context
        .repository
        .head_commit()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if head != current_target {
        return Err(MergeError::Failed(
            "current named stream reference and detached HEAD disagree".to_owned(),
        ));
    }
    if source_target == current_target {
        return Ok(status("up-to-date", current, source, 0));
    }
    if context
        .repository
        .is_ancestor(source_target, current_target)
        .map_err(|error| MergeError::Failed(error.to_string()))?
    {
        return Ok(status("ahead", current, source, 0));
    }

    if !force {
        refuse_worktree_changes(context, Some(source_target), "named stream merge")?;
    }

    let base = context
        .repository
        .merge_base(current_target, source_target)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let result = context
        .repository
        .merge_commits(base, current_target, source_target)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let timestamp = timestamp_now()?;
    let transaction = MergeTransaction {
        version: MERGE_TRANSACTION_VERSION,
        id: Uuid::new_v4().to_string(),
        origin: "stream-merge".to_owned(),
        mine_commit: current_target.to_string(),
        other_commit: source_target.to_string(),
        base: base.to_string(),
        partial_tree: result.partial_tree.to_string(),
        conflict_paths: result
            .conflicts
            .iter()
            .map(|conflict| conflict.path.clone())
            .collect(),
        resolution_paths: Vec::new(),
        target_ref: mine_ref,
        // WHY: Recovery reads a value that starts with `refs/` as a full reference. The default
        // stream is a branch and has no stream reference.
        source_stream: Some(if source == DEFAULT_STREAM {
            source_ref.clone()
        } else {
            source.to_owned()
        }),
        touched_paths: result.touched_paths.clone(),
        created_at: timestamp.clone(),
        sidequest_name: None,
        publish_remote: None,
        replay: None,
    };

    let cache = resolution_cache::read_workspace_resolution_cache(&paths)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let mut conflict_records = Vec::new();
    for conflict in &result.conflicts {
        let triple_hash = resolution_cache::triple_hash(
            conflict.base.bytes.as_deref(),
            conflict.mine.bytes.as_deref(),
            conflict.other.bytes.as_deref(),
            conflict.base.mode,
            conflict.mine.mode,
            conflict.other.mode,
        );
        if let Some(entry) = resolution_cache::lookup_in_cache(&cache, Some(&triple_hash)) {
            apply_cached_resolution(context, conflict, entry, &triple_hash)?;
        } else {
            conflict_records.push(conflict_record(
                conflict,
                SideRef {
                    r#ref: current.to_owned(),
                    name: current.to_owned(),
                    kind: "stream".to_owned(),
                    location: "local".to_owned(),
                    commit: current_target.to_string(),
                    extra: BTreeMap::new(),
                },
                SideRef {
                    r#ref: source.to_owned(),
                    name: source.to_owned(),
                    kind: "stream".to_owned(),
                    location: "local".to_owned(),
                    commit: source_target.to_string(),
                    extra: BTreeMap::new(),
                },
                triple_hash,
                "stream-merge",
                &timestamp,
            )?);
        }
    }
    let unresolved_count = conflict_records.len();
    let unresolved_paths = conflict_records
        .iter()
        .map(|record| record.path.clone())
        .collect::<BTreeSet<_>>();
    conflicts::write_conflict_store(&paths.conflicts_path(&context.worktree), conflict_records)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    sidecar::write_json_atomic(&transaction_path, &transaction)
        .map_err(|error| MergeError::Failed(error.to_string()))?;

    for write in &result.writes {
        materialize_write(
            &context.repo_root,
            &write.path,
            write.bytes.as_deref(),
            write.mode,
        )?;
    }
    for conflict in &result.conflicts {
        if !unresolved_paths.contains(conflict.path.as_str()) {
            continue;
        }
        materialize_write(
            &context.repo_root,
            &conflict.path,
            Some(&conflict.marker_bytes),
            conflict.mine.mode.or(conflict.other.mode),
        )?;
    }
    if unresolved_count != 0 {
        let conflict_path = paths.conflicts_path(&context.worktree);
        let (mut stored, existed) = conflicts::read_conflict_store(&conflict_path)
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        if existed {
            for record in &mut stored.conflicts {
                record.view_flushed = Some(true);
            }
            conflicts::write_conflict_store(&conflict_path, stored.conflicts)
                .map_err(|error| MergeError::Failed(error.to_string()))?;
        }
    }

    let status_name = if unresolved_count == 0 {
        "merged"
    } else {
        "conflicted"
    };
    let _ = force;
    if unresolved_count == 0 {
        Ok(status(status_name, current, source, unresolved_count))
    } else {
        Ok(conflicted_status(
            status_name,
            current,
            source,
            &transaction.mine_commit,
            &transaction.other_commit,
            unresolved_count,
            result
                .conflicts
                .iter()
                .filter(|conflict| unresolved_paths.contains(conflict.path.as_str()))
                .map(|conflict| &conflict.path),
        ))
    }
}

/// Completes the merge and never pushes. Only a command that asks for a push publishes, because
/// nobody has checked the result of a conflict yet. A merge that `sd sync` started names the push
/// that is still missing.
fn finish_merge_locked(
    context: &WorkspaceContext,
    expected_transaction_id: Option<&str>,
) -> Result<Value, MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    // Read this first, so that no error can follow a merge that is already complete.
    let next = read_transaction(&paths.merge_transaction_path(&context.worktree))?
        .and_then(|transaction| transaction.publish_remote)
        .map(|remote| push_command(context, &remote))
        .transpose()?;
    let mut value = continue_merge_locked(context, expected_transaction_id)?;
    if let Some(next) = next {
        value[0]["published"] = json!(false);
        value[0]["next"] = json!(next);
    }
    Ok(value)
}

/// Names the remote only if a plain `sd push` goes to a different one.
fn push_command(context: &WorkspaceContext, remote: &str) -> Result<String, MergeError> {
    let binding = stream::read_binding(context, &timestamp_now()?, false)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    Ok(if binding.remote.as_deref().unwrap_or("origin") == remote {
        "sd push".to_owned()
    } else {
        format!("sd push -R {remote}")
    })
}

fn continue_merge_locked(
    context: &WorkspaceContext,
    expected_transaction_id: Option<&str>,
) -> Result<Value, MergeError> {
    let _sample = crate::perf::sample("merge:continue");
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let transaction = read_transaction(&transaction_path)?.ok_or_else(|| {
        MergeError::Failed(
            "no merge in progress to continue; run 'sd merge <stream>' first".to_owned(),
        )
    })?;
    if let Some(expected_id) = expected_transaction_id {
        if transaction.id != expected_id {
            return Err(MergeError::Invalid(
                "active merge transaction changed; refresh and retry".to_owned(),
            ));
        }
    }
    if transaction.replay.is_some() {
        return rebase::resume(context, transaction, false);
    }
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "merge transaction exists but its conflict sidecar is missing".to_owned(),
        ));
    }
    if transaction.origin == "remote-pull" {
        if let Some(recovered) =
            recover_completed_remote_pull(context, &paths, &transaction, &store, &transaction_path)?
        {
            return Ok(recovered);
        }
    }
    validate_transaction_state(&context.repository, &transaction, &store)?;
    if !store.conflicts.is_empty() {
        return Err(MergeError::Failed(format!(
            "cannot continue; unresolved conflicts remain in {}",
            store
                .conflicts
                .iter()
                .map(|conflict| conflict.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let staged = context
        .repository
        .conflicted_index_paths()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !staged.is_empty() {
        return Err(MergeError::Failed(format!(
            "cannot continue; unresolved index stages remain in {}",
            staged.join(", ")
        )));
    }
    let accepted = transaction.accepted_paths();
    for path in &accepted {
        validate_resolution_mode(&context.repository, path)?;
        let bytes = context
            .repository
            .read_worktree_bytes(Path::new(path))
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        if let Some(bytes) = bytes.as_ref() {
            if conflicts::contains_conflict_marker(bytes) {
                return Err(MergeError::Failed(format!(
                    "cannot continue; conflict markers remain in {path}"
                )));
            }
        }
    }

    context
        .repository
        .require_commit_allowed()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let current = parse_oid(&transaction.mine_commit, "merge commit of mine")?;
    let other = parse_oid(&transaction.other_commit, "merge commit of other")?;
    let partial_tree = parse_oid(&transaction.partial_tree, "merge partial tree")?;
    let current_tree = context
        .repository
        .commit_tree_id(current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let tree = context.repository.with_index_transaction(|| {
        let staged = context.repository.conflicted_index_paths()?;
        if !staged.is_empty() {
            return Err(MergeError::Failed(format!(
                "cannot continue; unresolved index stages remain in {}",
                staged.join(", ")
            )));
        }
        context
            .repository
            .advance_unchanged_index_paths(current_tree, partial_tree, &accepted)?;
        replay_clean_transaction(context, &transaction)?;
        for path in &accepted {
            validate_resolution_mode(&context.repository, path)?;
        }
        context
            .repository
            .stage_resolved_paths(&accepted)
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        context
            .repository
            .write_tree_with_index_paths(partial_tree, &accepted)
            .map_err(MergeError::from)
    })?;

    let reference = context
        .repository
        .resolve_reference(&transaction.target_ref)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if reference.target != Some(current) {
        return Err(MergeError::Failed(format!(
            "merge target {} changed while the merge was in progress",
            transaction.target_ref
        )));
    }
    let signature = if transaction.origin == "sidequest-refresh" {
        let home = crate::config::platform_home_dir()
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        let workspace_dir = context.store.workspace_root();
        let workspace_root = workspace_dir.parent().ok_or_else(|| {
            MergeError::Failed("sidequest workspace directory has no repository parent".to_owned())
        })?;
        let identity =
            crate::config::resolve_commit_identity(&home, workspace_root, &context.repo_root)
                .map_err(|error| match error {
                    crate::config::CommitIdentityError::Invalid(message)
                    | crate::config::CommitIdentityError::Clock(message) => {
                        MergeError::Failed(message)
                    }
                })?;
        GitSignature {
            name: identity.name,
            email: identity.email,
            timestamp_seconds: identity.timestamp_seconds,
            offset_minutes: 0,
        }
    } else {
        configured_signature(context)?
    };
    let message = if transaction.origin == "sidequest-refresh" {
        transaction
            .sidequest_name
            .as_deref()
            .map(|name| format!("Refresh sidequest {name}"))
            .unwrap_or_else(|| "Refresh sidequest".to_owned())
    } else if transaction.origin == "remote-pull" {
        transaction
            .source_stream
            .as_deref()
            .map(|source| format!("Merge {source}"))
            .unwrap_or_else(|| "Merge".to_owned())
    } else {
        transaction
            .source_stream
            .as_deref()
            .map(|source| format!("Merge stream {source}"))
            .unwrap_or_else(|| "Merge stream".to_owned())
    };
    let commit = context
        .repository
        .commit_object(tree, &[current, other], &message, &signature, &signature)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    // A pull on a named stream moves the same state as a merge of two streams. Without this, HEAD
    // stays on the old commit and the merged files look like new edits.
    let stream_merge_update = if transaction.origin == "stream-merge"
        || (transaction.origin == "remote-pull"
            && transaction.target_ref.starts_with(STREAM_REF_PREFIX))
    {
        Some(prepare_stream_merge_state(
            context,
            &transaction.target_ref,
            commit,
        )?)
    } else {
        None
    };
    context
        .repository
        .update_reference_cas(&transaction.target_ref, commit, Some(current))
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if let Some((streams_path, previous_state, streams_state)) = stream_merge_update {
        if let Err(error) = advance_stream_merge_head(
            context,
            &transaction.target_ref,
            commit,
            &streams_path,
            &previous_state,
            &streams_state,
        ) {
            let _ = context.repository.update_reference_cas(
                &transaction.target_ref,
                current,
                Some(commit),
            );
            return Err(error);
        }
    }
    if transaction.origin == "remote-pull" {
        if let Some(branch) = transaction.target_ref.strip_prefix("refs/heads/") {
            if !branch.is_empty() {
                context
                    .repository
                    .attach_branch(branch, commit)
                    .map_err(|error| MergeError::Failed(error.to_string()))?;
            }
        }
    }
    if transaction.origin == "sidequest-refresh" {
        context
            .repository
            .set_head_detached(commit)
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        if let Some(name) = transaction.sidequest_name.as_deref() {
            let home = crate::config::platform_home_dir()
                .map_err(|error| MergeError::Failed(error.to_string()))?;
            complete_sidequest_refresh_after_merge(&home, name, &transaction.other_commit)?;
        }
    }
    clear_state(&paths, &context.worktree, &transaction_path)?;
    Ok(json!([{
        "status": "completed",
        "commit": commit.to_string(),
        "parents": [current.to_string(), other.to_string()],
        "stream": transaction.target_ref.trim_start_matches(STREAM_REF_PREFIX),
    }]))
}

fn abort_merge_locked(
    context: &WorkspaceContext,
    expected_transaction_id: Option<&str>,
) -> Result<Value, MergeError> {
    let _sample = crate::perf::sample("merge:abort");
    let paths = WorkspacePaths::new(context.store.workspace_root());
    if expected_transaction_id.is_none() {
        if let Some(receipt) = unreadable::abort(context, &paths)? {
            return Ok(receipt);
        }
    }
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let transaction = read_transaction(&transaction_path)?.ok_or_else(|| {
        MergeError::Failed(
            "no merge in progress to abort; run 'sd merge <stream>' first".to_owned(),
        )
    })?;
    if let Some(expected_id) = expected_transaction_id {
        if transaction.id != expected_id {
            return Err(MergeError::Invalid(
                "active merge transaction changed; refresh and retry".to_owned(),
            ));
        }
    }
    if transaction.replay.is_some() {
        return rebase::resume(context, transaction, true);
    }
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "merge transaction exists but its conflict sidecar is missing".to_owned(),
        ));
    }
    validate_transaction_state(&context.repository, &transaction, &store)?;

    let current = parse_oid(&transaction.mine_commit, "merge commit of mine")?;
    let other = parse_oid(&transaction.other_commit, "merge commit of other")?;
    let base = parse_oid(&transaction.base, "merge base")?;
    let touched = if transaction.touched_paths.is_empty() {
        union_changed_paths(&context.repository, base, current, other)?
    } else {
        transaction.touched_paths.clone()
    };
    let current_tree = context
        .repository
        .commit_tree_id(current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    for path in &touched {
        restore_path(&context.repo_root, &context.repository, current, path)?;
    }
    context
        .repository
        .reset_index_to_tree_incremental(current_tree)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    clear_state(&paths, &context.worktree, &transaction_path)?;
    Ok(json!([{
        "status": "aborted",
        "target": transaction.target_ref,
        "restored": touched,
    }]))
}

fn clear_state(
    paths: &WorkspacePaths,
    worktree: &str,
    transaction_path: &Path,
) -> Result<(), MergeError> {
    conflicts::write_conflict_store(&paths.conflicts_path(worktree), Vec::new())
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    fs::remove_file(transaction_path).map_err(|error| {
        MergeError::Failed(format!(
            "could not clear merge transaction {}: {error}",
            transaction_path.display()
        ))
    })?;
    Ok(())
}

fn read_transaction(path: &Path) -> Result<Option<MergeTransaction>, MergeError> {
    let _sample = crate::perf::sample("state:read");
    read_merge_transaction(path).map_err(MergeError::Failed)
}

fn validate_transaction_graph(
    repository: &GitRepository,
    transaction: &MergeTransaction,
) -> Result<(), MergeError> {
    validate_merge_transaction_graph(repository, transaction).map_err(MergeError::Failed)
}

fn validate_conflict_store(
    transaction: &MergeTransaction,
    store: &conflicts::CarriedConflictStore,
) -> Result<(), MergeError> {
    validate_merge_conflict_store(transaction, store).map_err(MergeError::Failed)
}

fn validate_transaction_state(
    repository: &GitRepository,
    transaction: &MergeTransaction,
    store: &conflicts::CarriedConflictStore,
) -> Result<(), MergeError> {
    let _sample = crate::perf::sample("merge:validate");
    validate_transaction_graph(repository, transaction)?;
    let current = parse_oid(&transaction.mine_commit, "merge commit of mine")?;
    let reference = repository
        .resolve_reference(&transaction.target_ref)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let head = repository
        .head_commit()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if reference.target != Some(current) || head != current {
        return Err(MergeError::Failed(format!(
            "merge target {} changed while the merge was in progress",
            transaction.target_ref
        )));
    }
    validate_conflict_store(transaction, store)
}

fn recover_completed_remote_pull(
    context: &WorkspaceContext,
    paths: &WorkspacePaths,
    transaction: &MergeTransaction,
    store: &conflicts::CarriedConflictStore,
    transaction_path: &Path,
) -> Result<Option<Value>, MergeError> {
    let Some(branch) = transaction
        .target_ref
        .strip_prefix("refs/heads/")
        .filter(|branch| !branch.is_empty())
    else {
        return Ok(None);
    };
    let current = parse_oid(&transaction.mine_commit, "merge commit of mine")?;
    let other = parse_oid(&transaction.other_commit, "merge commit of other")?;
    let reference = match context
        .repository
        .resolve_reference(&transaction.target_ref)
    {
        Ok(reference) => reference,
        Err(_) => return Ok(None),
    };
    let candidate = match reference.target {
        Some(candidate) => candidate,
        None => return Ok(None),
    };
    let head = match context.repository.head_commit() {
        Ok(head) => head,
        Err(_) => return Ok(None),
    };
    if candidate == current || head != candidate {
        return Ok(None);
    }
    if validate_transaction_graph(&context.repository, transaction).is_err()
        || validate_conflict_store(transaction, store).is_err()
        || !store.conflicts.is_empty()
    {
        return Ok(None);
    }
    let parents = match context.repository.commit_parents(candidate) {
        Ok(parents) => parents,
        Err(_) => return Ok(None),
    };
    if parents.as_slice() != [current, other] {
        return Ok(None);
    }
    let candidate_tree = match context.repository.commit_tree_id(candidate) {
        Ok(tree) => tree,
        Err(_) => return Ok(None),
    };
    let proved = finalize_completed_remote_pull_index(
        &context.repository,
        branch,
        candidate,
        candidate_tree,
        parse_oid(&transaction.partial_tree, "merge partial tree")?,
        &transaction.accepted_paths(),
        || clear_state(paths, &context.worktree, transaction_path),
    )?;
    if !proved {
        return Ok(None);
    }
    Ok(Some(json!([{
        "status": "completed",
        "commit": candidate.to_string(),
        "parents": [current.to_string(), other.to_string()],
        "stream": transaction.target_ref.trim_start_matches(STREAM_REF_PREFIX),
    }])))
}

fn finalize_completed_remote_pull_index<A>(
    repository: &GitRepository,
    branch: &str,
    candidate: Oid,
    candidate_tree: Oid,
    partial_tree: Oid,
    resolution_paths: &[String],
    after_recovery: A,
) -> Result<bool, MergeError>
where
    A: FnOnce() -> Result<(), MergeError>,
{
    // The retained-index proof and branch mutation share one acquired index.lock.
    let proved = repository.with_index_transaction(|| -> Result<bool, MergeError> {
        let staged = repository
            .list_index_entries()?
            .into_iter()
            .filter(|entry| (1..=3).contains(&entry.stage))
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        if !staged.is_empty() {
            return Ok(false);
        }
        let retained_tree =
            repository.write_tree_with_index_paths(partial_tree, resolution_paths)?;
        if candidate_tree != retained_tree {
            return Ok(false);
        }
        let current = repository
            .commit_parents(candidate)?
            .into_iter()
            .next()
            .ok_or_else(|| {
                MergeError::Failed("completed merge has no current parent".to_owned())
            })?;
        repository.advance_unchanged_index_paths(
            repository.commit_tree_id(current)?,
            candidate_tree,
            resolution_paths,
        )?;
        repository.attach_branch(branch, candidate)?;
        Ok(true)
    })?;
    if !proved {
        return Ok(false);
    }
    after_recovery()?;
    Ok(true)
}

fn replay_clean_transaction(
    context: &WorkspaceContext,
    transaction: &MergeTransaction,
) -> Result<(), MergeError> {
    if !transaction.conflict_paths.is_empty() {
        return Ok(());
    }
    let current = parse_oid(&transaction.mine_commit, "merge commit of mine")?;
    let other = parse_oid(&transaction.other_commit, "merge commit of other")?;
    let base = parse_oid(&transaction.base, "merge base")?;
    let expected_partial = parse_oid(&transaction.partial_tree, "merge partial tree")?;
    let result: GitMergeResult = context
        .repository
        .merge_commits(base, current, other)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if result.partial_tree != expected_partial
        || !result.conflicts.is_empty()
        || result.touched_paths != transaction.touched_paths
    {
        return Err(MergeError::Failed(
            "merge transaction evidence no longer matches the recorded merge result".to_owned(),
        ));
    }
    let accepted = transaction.accepted_paths();
    let unaccepted = transaction
        .touched_paths
        .iter()
        .filter(|path| !accepted.contains(path))
        .cloned()
        .collect::<Vec<_>>();
    let index_tree = context
        .repository
        .write_tree_with_index_paths(expected_partial, &unaccepted)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if index_tree != expected_partial {
        return Err(MergeError::Failed(
            "merge index changed while recovering a clean merge transaction; preserve the edits or accept reviewed transaction paths with 'sd resolve <path>'".to_owned(),
        ));
    }
    Ok(())
}

fn prepare_stream_merge_state(
    context: &WorkspaceContext,
    target_ref: &str,
    commit: Oid,
) -> Result<(PathBuf, StreamsState, StreamsState), MergeError> {
    let _sample = crate::perf::sample("merge:prepare-state");
    let stream_name = target_ref.strip_prefix(STREAM_REF_PREFIX).ok_or_else(|| {
        MergeError::Failed(format!(
            "stream merge target is not a named stream reference: {target_ref}"
        ))
    })?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let previous_state = read_streams(&paths)?;
    let mut next_state = previous_state.clone();
    let entry = next_state.streams.get_mut(stream_name).ok_or_else(|| {
        MergeError::Failed(format!(
            "stream merge target {stream_name} is missing from streams.json"
        ))
    })?;
    entry.tip = Some(commit.to_string());
    Ok((paths.streams_path(), previous_state, next_state))
}

fn advance_stream_merge_head(
    context: &WorkspaceContext,
    target_ref: &str,
    commit: Oid,
    streams_path: &Path,
    previous_state: &StreamsState,
    streams_state: &StreamsState,
) -> Result<(), MergeError> {
    let _sample = crate::perf::sample("merge:advance-head");
    let attached_to_target = context
        .repository
        .info()
        .head_name
        .as_deref()
        .is_some_and(|head_name| head_name == target_ref);
    stream::write_streams_state_file(streams_path, streams_state).map_err(MergeError::Failed)?;
    if !attached_to_target {
        if let Err(error) = context.repository.set_head_detached(commit) {
            let _ = stream::write_streams_state_file(streams_path, previous_state);
            return Err(MergeError::Failed(error.to_string()));
        }
    }
    Ok(())
}

fn read_streams(paths: &WorkspacePaths) -> Result<StreamsState, MergeError> {
    let state = match stream::read_streams_state_file(&paths.streams_path()) {
        Ok(Some(state)) => state,
        Ok(None) => {
            return Err(MergeError::Failed(
                "named stream state is missing; run 'sd stream' first".to_owned(),
            ));
        }
        Err(error) => return Err(MergeError::Failed(error)),
    };
    if state.schema_version != STREAMS_SCHEMA_VERSION {
        return Err(MergeError::Failed(format!(
            "unsupported stream state schema version {}",
            state.schema_version
        )));
    }
    Ok(state)
}

fn direct_reference_target(
    repository: &GitRepository,
    name: &str,
    label: &str,
) -> Result<Oid, MergeError> {
    let reference = repository
        .resolve_reference(name)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    reference.target.ok_or_else(|| {
        MergeError::Failed(format!(
            "stream {label} reference does not point directly to a commit"
        ))
    })
}

pub(crate) fn conflict_record(
    conflict: &GitMergeConflict,
    current: SideRef,
    source: SideRef,
    triple_hash: String,
    origin: &str,
    created_at: &str,
) -> Result<CarriedConflict, MergeError> {
    let base_mode = conflicts::mode_from_git(conflict.base.mode).map_err(|error| {
        MergeError::Failed(format!("cannot serialize base conflict file mode: {error}"))
    })?;
    let mine_mode = conflicts::mode_from_git(conflict.mine.mode).map_err(|error| {
        MergeError::Failed(format!("cannot serialize mine conflict file mode: {error}"))
    })?;
    let other_mode = conflicts::mode_from_git(conflict.other.mode).map_err(|error| {
        MergeError::Failed(format!(
            "cannot serialize other conflict file mode: {error}"
        ))
    })?;
    Ok(CarriedConflict {
        path: conflict.path.clone(),
        mine_ref: Some(current),
        other_ref: Some(source),
        cls: vec![DEFAULT_CHANGELIST.to_owned()],
        base: encode_optional(conflict.base.bytes.as_deref()),
        mine: encode_optional(conflict.mine.bytes.as_deref()),
        other: encode_optional(conflict.other.bytes.as_deref()),
        base_mode,
        mine_mode,
        other_mode,
        materialized: Some(encode_base64(&conflict.marker_bytes)),
        view_flushed: Some(false),
        created_at: created_at.to_owned(),
        origin: Some(origin.to_owned()),
        triple_hash: Some(triple_hash),
        decisions: None,
        extra: BTreeMap::new(),
    })
}

fn apply_cached_resolution(
    context: &WorkspaceContext,
    conflict: &GitMergeConflict,
    entry: &ResolutionCacheEntry,
    triple_hash: &str,
) -> Result<(), MergeError> {
    let _sample = crate::perf::sample("merge:reuse-resolution");
    let key = format!("file:{triple_hash}");
    let bytes = entry
        .decoded_resolution(&key)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let mode = conflicts::mode_to_git(entry.mode.as_deref()).map_err(|error| {
        MergeError::Failed(format!("invalid cached file mode for {key}: {error}"))
    })?;

    match bytes {
        Some(bytes) => {
            let mode = mode.ok_or_else(|| {
                MergeError::Failed(format!("cached file resolution {key} has no mode"))
            })?;
            materialize_write(&context.repo_root, &conflict.path, Some(&bytes), Some(mode))?;
            context
                .repository
                .add_worktree_path(&conflict.path, mode)
                .map_err(|error| MergeError::Failed(error.to_string()))?;
        }
        None => {
            remove_worktree_path(&context.repo_root.join(&conflict.path))?;
            context
                .repository
                .remove_path(Path::new(&conflict.path))
                .map_err(|error| MergeError::Failed(error.to_string()))?;
        }
    }
    Ok(())
}

pub(crate) fn configured_signature(context: &WorkspaceContext) -> Result<GitSignature, MergeError> {
    let name = signature_config(context, "user.name")?;
    let email = signature_config(context, "user.email")?;
    let timestamp_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| MergeError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_secs() as i64;
    Ok(GitSignature {
        name,
        email,
        timestamp_seconds,
        offset_minutes: 0,
    })
}

fn signature_config(context: &WorkspaceContext, key: &str) -> Result<String, MergeError> {
    let local = context
        .repository
        .local_config_value(key)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if let Some(value) = local.filter(|value| !value.trim().is_empty()) {
        return Ok(value);
    }
    context
        .repository
        .config_value(key)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| MergeError::Failed(format!("repository {key} is not configured")))
}

fn restore_path(
    repo_root: &Path,
    repository: &GitRepository,
    commit: Oid,
    relative: &str,
) -> Result<(), MergeError> {
    let path = Path::new(relative);
    let target = repo_root.join(path);
    let entry = repository
        .tree_path(commit, path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let Some(entry) = entry else {
        remove_worktree_path(&target)?;
        return Ok(());
    };
    if entry.mode == 0o40000 || entry.kind == Some(git2::ObjectType::Tree) {
        return Ok(());
    }
    let bytes = repository
        .read_blob(entry.oid)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    materialize_write(repo_root, relative, Some(&bytes), Some(entry.mode))
}

pub(crate) fn materialize_write(
    repo_root: &Path,
    relative: &str,
    bytes: Option<&[u8]>,
    mode: Option<i32>,
) -> Result<(), MergeError> {
    let _sample = crate::perf::sample("file:write");
    #[cfg(not(unix))]
    let _ = mode;

    let path = repo_root.join(relative);
    match bytes {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    MergeError::Failed(format!(
                        "could not create merge parent {}: {error}",
                        parent.display()
                    ))
                })?;
            }
            if let Ok(metadata) = fs::symlink_metadata(&path) {
                if metadata.is_dir() {
                    return Err(MergeError::Failed(format!(
                        "merge path is a directory: {relative}"
                    )));
                }
            }
            fs::write(&path, bytes).map_err(|error| {
                MergeError::Failed(format!(
                    "could not materialize merge path {relative}: {error}"
                ))
            })?;
            #[cfg(unix)]
            if mode == Some(0o100755) {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&path)
                    .map_err(|error| MergeError::Failed(error.to_string()))?
                    .permissions();
                permissions.set_mode(0o755);
                fs::set_permissions(&path, permissions)
                    .map_err(|error| MergeError::Failed(error.to_string()))?;
            }
        }
        None => remove_worktree_path(&path)?,
    }
    Ok(())
}

fn remove_worktree_path(path: &Path) -> Result<(), MergeError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
    .map_err(|error| {
        MergeError::Failed(format!(
            "could not remove merge path {}: {error}",
            path.display()
        ))
    })
}

fn union_changed_paths(
    repository: &GitRepository,
    base: Oid,
    mine: Oid,
    other: Oid,
) -> Result<Vec<String>, MergeError> {
    let base_map = repository
        .list_tree(base)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let mine_map = repository
        .list_tree(mine)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let other_map = repository
        .list_tree(other)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let mut all = BTreeSet::new();
    all.extend(base_map.keys().cloned());
    all.extend(mine_map.keys().cloned());
    all.extend(other_map.keys().cloned());
    Ok(all
        .into_iter()
        .filter(|path| {
            base_map.get(path) != mine_map.get(path) || base_map.get(path) != other_map.get(path)
        })
        .collect())
}

fn parse_oid(value: &str, label: &str) -> Result<Oid, MergeError> {
    Oid::from_str(value)
        .map_err(|error| MergeError::Failed(format!("invalid {label} {value}: {error}")))
}

fn encode_optional(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(encode_base64)
}

fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(*chunk.get(1).unwrap_or(&0));
        let third = u32::from(*chunk.get(2).unwrap_or(&0));
        let value = (first << 16) | (second << 8) | third;
        encoded.push(ALPHABET[((value >> 18) & 0x3f) as usize] as char);
        encoded.push(ALPHABET[((value >> 12) & 0x3f) as usize] as char);
        encoded.push(if chunk.len() > 1 {
            ALPHABET[((value >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            ALPHABET[(value & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    encoded
}

fn timestamp_now() -> Result<String, MergeError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .map_err(|_| MergeError::Failed("system clock is before Unix epoch".to_owned()))
}

fn status(status: &str, stream: &str, source: &str, conflicts: usize) -> Value {
    json!([{
        "status": status,
        "stream": stream,
        "source": source,
        "conflicts": conflicts,
    }])
}

fn conflicted_status<'a, I>(
    status: &str,
    stream: &str,
    source: &str,
    current: &str,
    other: &str,
    conflicts: usize,
    unresolved_paths: I,
) -> Value
where
    I: IntoIterator<Item = &'a String>,
{
    let mut data = vec![json!({
        "status": status,
        "stream": stream,
        "source": source,
        "mine": current,
        "other": other,
        "conflicts": conflicts,
    })];
    data.extend(unresolved_paths.into_iter().map(|path| {
        json!({
            "path": path,
            "status": "unresolved",
        })
    }));
    Value::Array(data)
}

enum MergeMode {
    Start {
        source: String,
        force: bool,
    },
    Ancestry {
        source: String,
        preview: bool,
        reason: Option<String>,
    },
    Continue,
    Abort,
}

fn parse_mode(args: &[String]) -> Result<MergeMode, MergeError> {
    if args.is_empty() {
        return Err(MergeError::Invalid(
            "usage: merge <stream> [-f] | merge continue | merge abort".to_owned(),
        ));
    }
    if args == ["continue"] {
        return Ok(MergeMode::Continue);
    }
    if args == ["abort"] {
        return Ok(MergeMode::Abort);
    }
    if args.first().map(String::as_str) == Some("ancestry") {
        let mut source = None;
        let mut preview = false;
        let mut reason = None;
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "-n" => preview = true,
                "-d" => {
                    index += 1;
                    reason = Some(args.get(index).cloned().ok_or_else(|| {
                        MergeError::Invalid(
                            "usage: merge ancestry <remote>/<branch> [-n] [-d <reason>]".to_owned(),
                        )
                    })?);
                }
                value if !value.starts_with('-') && source.is_none() => {
                    source = Some(value.to_owned())
                }
                _ => {
                    return Err(MergeError::Invalid(
                        "usage: merge ancestry <remote>/<branch> [-n] [-d <reason>]".to_owned(),
                    ));
                }
            }
            index += 1;
        }
        return source
            .map(|source| MergeMode::Ancestry {
                source,
                preview,
                reason,
            })
            .ok_or_else(|| {
                MergeError::Invalid(
                    "usage: merge ancestry <remote>/<branch> [-n] [-d <reason>]".to_owned(),
                )
            });
    }
    let mut source = None;
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "-f" if source.is_some() || !force => force = true,
            value if !value.starts_with('-') && source.is_none() => source = Some(value.to_owned()),
            _ => {
                return Err(MergeError::Invalid(
                    "usage: merge <stream> [-f] | merge continue | merge abort".to_owned(),
                ));
            }
        }
    }
    source
        .map(|source| MergeMode::Start { source, force })
        .ok_or_else(|| {
            MergeError::Invalid(
                "usage: merge <stream> [-f] | merge continue | merge abort".to_owned(),
            )
        })
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
