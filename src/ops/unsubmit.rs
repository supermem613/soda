use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use git2::Oid;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::locks::{self, GuardedError};
use crate::sidecar::{
    self, OpenedFile, PendingChangelist, PendingState, WorkspaceState, STATE_VERSION,
};
use crate::snapshot::{capture_history_snapshot, CaptureReuse};
#[cfg(test)]
use crate::transaction_markers::validate_unsubmit_transaction_shape as validate_transaction_shape;
pub(crate) use crate::transaction_markers::UnsubmitTransactionState;
use crate::transaction_markers::{
    derive_unsubmit_expected_paths, inspect_unsubmit_transaction as inspect_unsubmit_marker,
    parse_unsubmit_oid, read_unsubmit_transaction, unsubmit_base_ref, unsubmit_transaction_mode,
    validate_merge_restart_transaction, validate_unsubmit_restart_transaction,
    validate_unsubmit_transaction, ExpectedPath, TransactionPhase, UnsubmitMode,
    UnsubmitTransaction, UNSUBMIT_RANGE_TRANSACTION_VERSION as RANGE_TRANSACTION_VERSION,
    UNSUBMIT_RECOVERY_REF_PREFIX as RECOVERY_REF_PREFIX,
    UNSUBMIT_TRANSACTION_VERSION as TRANSACTION_VERSION,
};
use crate::undo::{
    read_snapshot_manifest, read_undo_retention, record_successful_mutation_with_retention,
    saved_state_reference, snapshot_path, HistoryDirection, SnapshotLabel, UndoOperation,
    UndoSnapshotRef, UndoStatus,
};
use crate::workspace::default_pending_state;
use crate::workspace_init::WorkspaceContext;
use crate::workspace_paths::WorkspacePaths;

pub(crate) const COMMAND: &str = "unsubmit";

#[derive(Debug)]
pub enum UnsubmitError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for UnsubmitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for UnsubmitError {}

struct UnsubmitContext {
    repo_root: PathBuf,
    workspace: WorkspacePaths,
    worktree: String,
    session: WorkspaceContext,
    /// The id of a new operation. A resumed one keeps its own id.
    event_id: String,
}

/// `stream` is set only for a named stream, which has a detached HEAD.
struct UnsubmitTarget {
    reference: String,
    stream: Option<crate::stream::UnsubmitStream>,
}

#[derive(Debug)]
struct RangePlan {
    base: Oid,
    old_tip: Oid,
    removed_commits: usize,
    expected: Vec<ExpectedPath>,
}

pub fn run(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, UnsubmitError> {
    let range = args.iter().filter(|arg| arg.as_str() == "-a").count();
    let dry_run = args.iter().filter(|arg| arg.as_str() == "-n").count();
    if args.iter().any(|arg| arg != "-a" && arg != "-n")
        || range > 1
        || dry_run > 1
        || (dry_run == 1 && range == 0)
    {
        return Err(UnsubmitError::Invalid("usage: unsubmit".to_owned()));
    }
    let mode = if range == 1 {
        UnsubmitMode::Range
    } else {
        UnsubmitMode::Single
    };
    let dry_run = dry_run == 1;

    let timestamp = current_timestamp()?;
    let workspace_context =
        crate::workspace_init::cli_workspace_for_transaction_recovery(repo_root, timestamp.clone())
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
    let workspace = workspace_paths(&workspace_context.repository)?;
    let context = UnsubmitContext {
        repo_root: workspace_context.repo_root.clone(),
        workspace,
        worktree: workspace_context.worktree.clone(),
        session: workspace_context,
        event_id: journal_event_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
    };
    run_unsubmit_guarded(
        &context,
        &timestamp,
        mode,
        dry_run,
        locks::LockOptions::default(),
    )
}

fn run_unsubmit_guarded(
    context: &UnsubmitContext,
    timestamp: &str,
    mode: UnsubmitMode,
    dry_run: bool,
    lock_options: locks::LockOptions,
) -> Result<Value, UnsubmitError> {
    let worktree_lock = locks::LockResource::worktree(context.workspace.root(), &context.worktree);
    locks::run_guarded_resource(&worktree_lock, lock_options.clone(), || {
        // Re-discover the repository under the Worktree lock so HEAD, detached status, and
        // repository state reflect live Git refs instead of pre-lock cached RepositoryInfo.
        let repository = GitRepository::discover(&context.repo_root).map_err(git_error)?;
        run_locked(
            &repository,
            context,
            timestamp,
            mode,
            dry_run,
            &lock_options,
        )
    })
    .map_err(|error: GuardedError<UnsubmitError>| UnsubmitError::Failed(error.to_string()))
}

fn run_locked(
    repository: &GitRepository,
    context: &UnsubmitContext,
    timestamp: &str,
    mode: UnsubmitMode,
    dry_run: bool,
    lock_options: &locks::LockOptions,
) -> Result<Value, UnsubmitError> {
    let merge_path = context.workspace.merge_transaction_path(&context.worktree);
    if fs::metadata(&merge_path).is_ok() {
        let barrier = "a merge transaction is in progress; unsubmit is blocked";
        if let Err(error) = validate_merge_restart_transaction(
            repository,
            context.workspace.root(),
            &context.worktree,
        ) {
            return Err(UnsubmitError::Failed(format!("{barrier}: {error}")));
        }
        return Err(UnsubmitError::Failed(barrier.to_owned()));
    }

    let transaction_path = context
        .workspace
        .unsubmit_transaction_path(&context.worktree);
    match inspect_unsubmit_transaction(&transaction_path)? {
        UnsubmitTransactionState::Active => {
            let transaction = read_transaction(&transaction_path)?.ok_or_else(|| {
                UnsubmitError::Failed(format!(
                    "unsubmit recovery marker {} disappeared during startup",
                    transaction_path.display()
                ))
            })?;
            if dry_run {
                return Err(UnsubmitError::Failed(
                    "cannot preview while an unsubmit transaction exists".to_owned(),
                ));
            }
            // Target ref is only known after inspecting the worktree's transaction or HEAD under
            // the Worktree lock. Acquiring RepoRef here preserves strict ascending scope order.
            let ref_lock =
                locks::LockResource::repo_ref(context.workspace.root(), &transaction.target_ref);
            debug_assert!(locks::LockScopeKind::Worktree < ref_lock.scope());
            return locks::run_guarded_resource(&ref_lock, lock_options.clone(), || {
                resume_transaction(repository, context, &transaction_path, transaction)
            })
            .map_err(|error: GuardedError<UnsubmitError>| {
                UnsubmitError::Failed(error.to_string())
            });
        }
        UnsubmitTransactionState::Complete | UnsubmitTransactionState::Missing => {}
    }

    let stream = if repository.info().detached {
        let stream =
            crate::stream::unsubmit_stream(&context.workspace, &context.worktree, repository)
                .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
        Some(stream.ok_or_else(|| {
            UnsubmitError::Failed(
                "cannot unsubmit detached HEAD outside a named Soda stream".to_owned(),
            )
        })?)
    } else {
        None
    };
    if repository.info().state != crate::git_engine::RepositoryState::Clean {
        return Err(UnsubmitError::Failed(
            "a repository operation is in progress; unsubmit is blocked".to_owned(),
        ));
    }
    let target_ref = match &stream {
        Some(stream) => stream.reference.clone(),
        None => repository.info().head_name.clone().ok_or_else(|| {
            UnsubmitError::Failed("cannot identify the active branch ref".to_owned())
        })?,
    };
    // Target ref is only known after inspecting HEAD under the Worktree lock.
    // Acquiring RepoRef here preserves strict ascending scope order.
    let ref_lock = locks::LockResource::repo_ref(context.workspace.root(), &target_ref);
    debug_assert!(locks::LockScopeKind::Worktree < ref_lock.scope());
    locks::run_guarded_resource(&ref_lock, lock_options.clone(), || {
        run_locked_for_ref(
            repository,
            context,
            timestamp,
            mode,
            dry_run,
            &transaction_path,
            UnsubmitTarget {
                reference: target_ref,
                stream,
            },
        )
    })
    .map_err(|error: GuardedError<UnsubmitError>| UnsubmitError::Failed(error.to_string()))
}

fn run_locked_for_ref(
    repository: &GitRepository,
    context: &UnsubmitContext,
    timestamp: &str,
    mode: UnsubmitMode,
    dry_run: bool,
    transaction_path: &Path,
    target: UnsubmitTarget,
) -> Result<Value, UnsubmitError> {
    let UnsubmitTarget {
        reference: target_ref,
        stream,
    } = target;
    let stream_name = stream.as_ref().map(|stream| stream.name.clone());
    let old_tip = repository.head_commit().map_err(git_error)?;
    let active_target = repository
        .resolve_reference(&target_ref)
        .map_err(git_error)?;
    if active_target.target != Some(old_tip) {
        return Err(UnsubmitError::Failed(format!(
            "cannot unsubmit because {target_ref} does not point at HEAD {old_tip}"
        )));
    }

    let pending_path = context.workspace.pending_path(&context.worktree);
    let (pending, _) =
        sidecar::read_pending(&pending_path, default_pending_state(timestamp.to_owned()))
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
    let opened = pending
        .changelists
        .values()
        .map(|changelist| changelist.files.len())
        .sum::<usize>();
    if opened > 0 {
        return Err(UnsubmitError::Failed(format!(
            "{opened} opened file(s) block unsubmit"
        )));
    }

    let dirty = repository
        .diff_commit_to_worktree(old_tip)
        .map_err(git_error)?
        .into_iter()
        .filter(|entry| {
            let path = entry
                .new_path
                .as_deref()
                .or(entry.old_path.as_deref())
                .unwrap_or_default();
            // Unsubmit writes no worktree files, so a nested repository is safe.
            !is_workspace_artifact(path) && !crate::git_engine::is_nested_repository_entry(path)
        })
        .collect::<Vec<_>>();
    if let Some(entry) = dirty.first() {
        let path = entry
            .new_path
            .as_deref()
            .or(entry.old_path.as_deref())
            .unwrap_or("<unknown>");
        return Err(UnsubmitError::Failed(format!(
            "worktree or index changes block unsubmit: {path}"
        )));
    }

    if mode == UnsubmitMode::Range {
        let plan = prepare_range_plan(repository, old_tip, stream.as_ref())?;
        let operation_id = context.event_id.clone();
        if dry_run {
            return Ok(range_result(&plan, &operation_id, true, None, None));
        }

        let changelist = (!plan.expected.is_empty()).then(|| format!("unsubmit-{operation_id}"));
        let recovery_ref = format!("{RECOVERY_REF_PREFIX}{operation_id}");
        repository
            .update_reference(&recovery_ref, old_tip)
            .map_err(git_error)?;
        let transaction = UnsubmitTransaction {
            version: RANGE_TRANSACTION_VERSION,
            mode: Some(mode),
            operation_id,
            target_ref,
            stream: stream_name,
            old_tip: old_tip.to_string(),
            parent: None,
            base: Some(plan.base.to_string()),
            expected: plan.expected,
            changelist,
            removed_commits: plan.removed_commits,
            recovery_ref,
            phase: TransactionPhase::Prepared,
            created_at: timestamp.to_owned(),
            updated_at: timestamp.to_owned(),
        };
        save_state_before(context, &transaction, &pending)?;
        write_transaction(transaction_path, &transaction)?;
        return resume_transaction(repository, context, transaction_path, transaction);
    }

    let published = repository
        .remote_branches_containing(old_tip)
        .map_err(git_error)?;
    if let Some(remote) = published.first() {
        return Err(UnsubmitError::Failed(format!(
            "cannot unsubmit {old_tip}; it is published or reachable from {remote}"
        )));
    }

    let parents = repository.commit_parents(old_tip).map_err(git_error)?;
    let parent = match parents.as_slice() {
        [] => {
            return Err(UnsubmitError::Failed(format!(
                "cannot unsubmit root commit {old_tip}; root support is deferred"
            )))
        }
        [parent] => *parent,
        parents => {
            return Err(UnsubmitError::Failed(format!(
                "cannot unsubmit merge commit {old_tip}; it has {} parents",
                parents.len()
            )))
        }
    };
    let expected = derive_expected_paths(repository, parent, old_tip)?;
    let operation_id = context.event_id.clone();
    let recovery_ref = format!("{RECOVERY_REF_PREFIX}{operation_id}");
    let changelist = format!("unsubmit-{operation_id}");
    repository
        .update_reference(&recovery_ref, old_tip)
        .map_err(git_error)?;

    let transaction = UnsubmitTransaction {
        version: TRANSACTION_VERSION,
        mode: None,
        operation_id,
        target_ref,
        stream: stream_name,
        old_tip: old_tip.to_string(),
        parent: Some(parent.to_string()),
        base: None,
        expected,
        changelist: Some(changelist),
        removed_commits: 0,
        recovery_ref,
        phase: TransactionPhase::Prepared,
        created_at: timestamp.to_owned(),
        updated_at: timestamp.to_owned(),
    };
    save_state_before(context, &transaction, &pending)?;
    write_transaction(transaction_path, &transaction)?;
    resume_transaction(repository, context, transaction_path, transaction)
}

/// Fetches the branch that decides which commits are published. Returns its ref.
fn refresh_upstream(
    repository: &GitRepository,
    stream: Option<&crate::stream::UnsubmitStream>,
) -> Result<String, UnsubmitError> {
    let upstream = match stream {
        Some(stream) => stream.upstream.clone(),
        None => repository.upstream_reference().map_err(git_error)?,
    }
    .ok_or_else(|| {
        UnsubmitError::Failed(
            "cannot unsubmit range because the active branch has no authoritative upstream"
                .to_owned(),
        )
    })?;
    if let Some(remote_branch) = upstream.strip_prefix("refs/remotes/") {
        let (remote_name, branch_name) = remote_branch.split_once('/').ok_or_else(|| {
            UnsubmitError::Failed(format!(
                "cannot refresh authoritative upstream {upstream}: malformed remote reference"
            ))
        })?;
        let refspec = format!("+refs/heads/{branch_name}:refs/remotes/{remote_name}/{branch_name}");
        repository
            .fetch_remote(remote_name, &[refspec.as_str()])
            .map_err(|error| {
                UnsubmitError::Failed(format!(
                    "cannot refresh authoritative upstream {upstream}: {}",
                    git_error(error)
                ))
            })?;
    }
    Ok(upstream)
}

fn prepare_range_plan(
    repository: &GitRepository,
    old_tip: Oid,
    stream: Option<&crate::stream::UnsubmitStream>,
) -> Result<RangePlan, UnsubmitError> {
    let _sample = crate::perf::sample("unsubmit:plan");
    let upstream = refresh_upstream(repository, stream)?;
    let authoritative = repository
        .resolve_reference(&upstream)
        .map_err(git_error)?
        .target
        .ok_or_else(|| {
            UnsubmitError::Failed(format!(
                "cannot unsubmit range because upstream {upstream} has no commit target"
            ))
        })?;
    if authoritative == old_tip {
        return Err(UnsubmitError::Failed(format!(
            "cannot unsubmit range because HEAD {old_tip} already equals the authoritative upstream {authoritative}"
        )));
    }
    let base = repository
        .merge_base(old_tip, authoritative)
        .map_err(git_error)?;
    if base == old_tip {
        return Err(UnsubmitError::Failed(format!(
            "cannot unsubmit range because HEAD {old_tip} has no unpublished commits after merge base {base}"
        )));
    }

    let commits = repository.commit_range(base, old_tip).map_err(git_error)?;
    if commits.is_empty() {
        return Err(UnsubmitError::Failed(
            "cannot unsubmit range because no commits are outside the merge base".to_owned(),
        ));
    }
    if let Some((commit, remote)) = published_commit(repository, &commits)? {
        return Err(UnsubmitError::Failed(format!(
            "cannot unsubmit {old_tip}; commit {commit} is published or reachable from {remote}"
        )));
    }

    Ok(RangePlan {
        base,
        old_tip,
        removed_commits: commits.len(),
        expected: derive_expected_paths(repository, base, old_tip)?,
    })
}

fn range_result(
    plan: &RangePlan,
    operation_id: &str,
    dry_run: bool,
    changelist: Option<String>,
    recovery_ref: Option<String>,
) -> Value {
    let reopened = reopened_counts(&plan.expected);
    json!({
        "operationId": operation_id,
        "mode": "range",
        "dryRun": dry_run,
        "base": plan.base.to_string(),
        "oldTip": plan.old_tip.to_string(),
        "newTip": (!dry_run).then(|| plan.base.to_string()),
        "removedCommits": plan.removed_commits,
        "changelist": changelist,
        "recoveryRef": recovery_ref,
        "reopened": reopened,
    })
}

fn resume_transaction(
    repository: &GitRepository,
    context: &UnsubmitContext,
    transaction_path: &Path,
    mut transaction: UnsubmitTransaction,
) -> Result<Value, UnsubmitError> {
    let old_tip = parse_transaction_oid(&transaction.old_tip, "old tip")?;
    let parent = parse_transaction_oid(transaction_base_ref(&transaction)?, "base")?;
    let parent_text = parent.to_string();
    validate_transaction(repository, &transaction, old_tip, parent)?;
    assert_worktree_matches_old_tip(repository, &transaction, old_tip)?;
    if !phase_at_least(transaction.phase, TransactionPhase::IndexRestored) {
        assert_index_matches_old_tip_or_parent(repository, old_tip, parent)?;
    }

    if !phase_at_least(transaction.phase, TransactionPhase::RefMoved) {
        let target = repository
            .resolve_reference(&transaction.target_ref)
            .map_err(git_error)?
            .target;
        match target {
            Some(target) if target == old_tip => {
                repository
                    .update_reference_cas(&transaction.target_ref, parent, Some(old_tip))
                    .map_err(git_error)?;
            }
            Some(target) if target == parent => {}
            Some(target) => {
                return Err(UnsubmitError::Failed(format!(
                    "unsubmit target ref {} is {target}, expected {} or {}",
                    transaction.target_ref, old_tip, parent
                )));
            }
            None => {
                return Err(UnsubmitError::Failed(format!(
                    "unsubmit target ref {} has no commit target",
                    transaction.target_ref
                )));
            }
        }
        if let Some(name) = transaction.stream.as_deref() {
            crate::stream::record_unsubmitted_head(
                &context.workspace,
                &context.worktree,
                repository,
                name,
                (old_tip, parent),
            )
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
        }
        transaction.phase = TransactionPhase::RefMoved;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else {
        assert_target_at_parent(repository, &transaction, parent)?;
    }

    if !phase_at_least(transaction.phase, TransactionPhase::IndexRestored) {
        assert_worktree_matches_old_tip(repository, &transaction, old_tip)?;
        assert_index_matches_old_tip_or_parent(repository, old_tip, parent)?;
        let parent_tree = repository.commit_tree_id(parent).map_err(git_error)?;
        repository.read_tree(parent_tree).map_err(git_error)?;
        let index_tree = repository.write_tree().map_err(git_error)?;
        if index_tree != parent_tree {
            return Err(UnsubmitError::Failed(
                "restored index does not match the unsubmitted parent".to_owned(),
            ));
        }
        transaction.phase = TransactionPhase::IndexRestored;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else {
        assert_index_matches_parent(repository, &transaction, parent)?;
    }

    let pending_path = context.workspace.pending_path(&context.worktree);
    let (mut pending, _) = sidecar::read_pending(
        &pending_path,
        default_pending_state(transaction.updated_at.clone()),
    )
    .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
    if !phase_at_least(transaction.phase, TransactionPhase::PendingRecorded) {
        record_pending(&mut pending, context, &transaction)?;
        crate::workspace_store::WorkspaceStore::write_pending_to_path(&pending_path, &pending)
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
        transaction.phase = TransactionPhase::PendingRecorded;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else {
        assert_pending_matches(&pending, &transaction)?;
    }

    let state_path = context.workspace.state_path(&context.worktree);
    let (mut state, _) = sidecar::read_state_strict(
        &state_path,
        WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        },
    )
    .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
    if !phase_at_least(transaction.phase, TransactionPhase::StateUpdated) {
        if state
            .last_known_head
            .as_deref()
            .is_some_and(|head| head != transaction.old_tip && head != parent_text)
        {
            return Err(UnsubmitError::Failed(
                "workspace state does not match the unsubmit transaction".to_owned(),
            ));
        }
        state.last_known_head = Some(parent_text.clone());
        state.last_reconcile_at = Some(current_timestamp()?);
        sidecar::write_state(&state_path, &state)
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
        transaction.phase = TransactionPhase::StateUpdated;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else if state.last_known_head.as_deref() != Some(parent_text.as_str()) {
        return Err(UnsubmitError::Failed(
            "workspace state does not match the completed unsubmit transaction".to_owned(),
        ));
    }

    if !phase_at_least(transaction.phase, TransactionPhase::Complete) {
        transaction.phase = TransactionPhase::Complete;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    }
    fs::remove_file(transaction_path).map_err(|source| {
        UnsubmitError::Failed(format!(
            "could not remove completed unsubmit transaction {}: {source}",
            transaction_path.display()
        ))
    })?;

    if let Some(reference) = record_undo(repository, context, &transaction, &pending)? {
        transaction.recovery_ref = reference;
    }

    let reopened = reopened_counts(&transaction.expected);
    if transaction_mode(&transaction) == UnsubmitMode::Range {
        Ok(json!({
            "operationId": transaction.operation_id,
            "mode": "range",
            "dryRun": false,
            "base": parent_text.clone(),
            "oldTip": transaction.old_tip,
            "newTip": parent_text.clone(),
            "removedCommits": transaction.removed_commits,
            "changelist": transaction.changelist,
            "recoveryRef": transaction.recovery_ref,
            "reopened": reopened,
        }))
    } else {
        Ok(json!({
            "operationId": transaction.operation_id,
            "oldTip": transaction.old_tip,
            "newTip": parent_text.clone(),
            "parent": parent_text,
            "changelist": transaction.changelist,
            "recoveryRef": transaction.recovery_ref,
            "reopened": reopened,
        }))
    }
}

fn expected_file_paths(transaction: &UnsubmitTransaction) -> Vec<String> {
    let paths = transaction.expected.iter();
    paths.map(|entry| entry.path.clone()).collect()
}

fn saved_state_path(
    context: &UnsubmitContext,
    transaction: &UnsubmitTransaction,
    label: SnapshotLabel,
) -> Result<PathBuf, UnsubmitError> {
    snapshot_path(context.workspace.root(), &transaction.operation_id, label)
        .map_err(|error| UnsubmitError::Failed(error.to_string()))
}

/// INVARIANT: This runs before the first change. A resumed run finds an incomplete history
/// rewrite, so it must never save that state as the one that undo returns to.
fn save_state_before(
    context: &UnsubmitContext,
    transaction: &UnsubmitTransaction,
    pending: &PendingState,
) -> Result<(), UnsubmitError> {
    capture_history_snapshot(
        &context.session,
        pending,
        &saved_state_path(context, transaction, SnapshotLabel::Before)?,
        &transaction.created_at,
        Some(&expected_file_paths(transaction)),
        &CaptureReuse::default(),
    )
    .map(drop)
    .map_err(UnsubmitError::Failed)
}

/// Adds the finished unsubmit to the undo history. Returns the ref that protects the old tip then.
/// The transaction file is part of the workspace, so it must be gone before the state is saved.
fn record_undo(
    repository: &GitRepository,
    context: &UnsubmitContext,
    transaction: &UnsubmitTransaction,
    pending: &PendingState,
) -> Result<Option<String>, UnsubmitError> {
    let _sample = crate::perf::sample("unsubmit:undo-record");
    let failed = |error: String| {
        UnsubmitError::Failed(format!(
            "unsubmitted {}, but recording undo history failed: {error}",
            transaction.old_tip
        ))
    };
    let before_path = saved_state_path(context, transaction, SnapshotLabel::Before)?;
    // A transaction of an older sd has no saved state. It finishes without undo.
    if !before_path.is_file() {
        return Ok(None);
    }
    let before = saved_state_ref(&before_path).map_err(failed)?;
    let timestamp = current_timestamp()?;
    let after = capture_history_snapshot(
        &context.session,
        pending,
        &saved_state_path(context, transaction, SnapshotLabel::After)?,
        &timestamp,
        Some(&expected_file_paths(transaction)),
        &CaptureReuse {
            base: Some(&before_path),
            ..Default::default()
        },
    )
    .map_err(failed)?;
    let mut argv = vec![COMMAND.to_owned()];
    if transaction_mode(transaction) == UnsubmitMode::Range {
        argv.push("-a".to_owned());
    }
    let store = &context.session.store;
    let retention =
        read_undo_retention(context.workspace.root()).map_err(|error| failed(error.to_string()))?;
    record_successful_mutation_with_retention(
        store.undo_history_path(),
        store.undo_lock_path(),
        store.undo_snapshot_root(),
        UndoOperation {
            extra: Default::default(),
            event_id: transaction.operation_id.clone(),
            command: COMMAND.to_owned(),
            argv,
            worktree: context.worktree.clone(),
            status: UndoStatus::Ok,
            recorded_at: timestamp.clone(),
            before,
            after,
            worktree_extra: None,
            stash: None,
        },
        &timestamp,
        retention,
    )
    .map_err(|error| failed(error.to_string()))?;

    let saved_ref = saved_state_reference(&before_path);
    let old_tip = parse_transaction_oid(&transaction.old_tip, "old tip")?;
    let protected = saved_ref.filter(|name| {
        repository
            .resolve_reference(name)
            .is_ok_and(|reference| reference.target == Some(old_tip))
    });
    if protected.is_some() {
        // The unsubmit is complete. A ref that stays here only keeps the old commits longer.
        let _ = repository.delete_reference(&transaction.recovery_ref, Some(old_tip));
    }
    Ok(protected)
}

fn saved_state_ref(path: &Path) -> Result<UndoSnapshotRef, String> {
    let manifest = read_snapshot_manifest(path).map_err(|error| error.to_string())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(UndoSnapshotRef {
        file: path.to_string_lossy().into_owned(),
        rel: name.into_owned(),
        state_hash: manifest.state_hash,
    })
}

/// Undo of a submit and redo of an unsubmit take commits off the branch. Both follow the same rule
/// as unsubmit: a published commit stays.
pub(crate) fn assert_history_move_allowed(
    context: &WorkspaceContext,
    direction: HistoryDirection,
    operation: &UndoOperation,
) -> Result<(), UnsubmitError> {
    let (action, base, tip) = match (direction, operation.command.as_str()) {
        (HistoryDirection::Undo, "submit") => ("undo", &operation.before, &operation.after),
        (HistoryDirection::Redo, COMMAND) => ("redo", &operation.after, &operation.before),
        _ => return Ok(()),
    };
    let saved_head = |saved: &UndoSnapshotRef| {
        read_snapshot_manifest(&saved.file)
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?
            .head
            .map(|head| parse_transaction_oid(&head, "saved commit"))
            .transpose()
    };
    let (base, Some(tip)) = (saved_head(base)?, saved_head(tip)?) else {
        return Ok(());
    };
    let repository = &context.repository;
    if operation.command == COMMAND && operation.argv.iter().any(|arg| arg == "-a") {
        let workspace = workspace_paths(repository)?;
        let stream = if repository.info().detached {
            crate::stream::unsubmit_stream(&workspace, &context.worktree, repository)
                .map_err(|error| UnsubmitError::Failed(error.to_string()))?
        } else {
            None
        };
        refresh_upstream(repository, stream.as_ref())?;
    }
    // Commits on top of the saved ones, for example from a pull, would go away too.
    let head = repository.info().head.as_deref();
    let head = head
        .map(|head| parse_transaction_oid(head, "HEAD"))
        .transpose()?;
    let last = match head {
        Some(head) if repository.is_ancestor(tip, head).map_err(git_error)? => head,
        _ => tip,
    };
    let commits = match base {
        Some(base) => repository.commit_range(base, last).map_err(git_error)?,
        // The first commit has no base. Everything that contains it goes away.
        None => vec![tip],
    };
    match published_commit(repository, &commits)? {
        Some((commit, remote)) => Err(UnsubmitError::Failed(format!(
            "cannot {action} {} {}; commit {commit} is published or reachable from {remote}. \
             Submit a new change that reverses it instead",
            operation.command, operation.event_id
        ))),
        None => Ok(()),
    }
}

fn published_commit(
    repository: &GitRepository,
    commits: &[Oid],
) -> Result<Option<(Oid, String)>, UnsubmitError> {
    for commit in commits {
        let remotes = repository.remote_branches_containing(*commit);
        if let Some(remote) = remotes.map_err(git_error)?.first() {
            return Ok(Some((*commit, remote.to_string())));
        }
    }
    Ok(None)
}

fn reopened_counts(expected: &[ExpectedPath]) -> Value {
    let mut reopened = json!({
        "add": 0,
        "edit": 0,
        "delete": 0,
        "total": expected.len(),
    });
    for entry in expected {
        let key = entry.action.as_str();
        if let Some(value) = reopened.get(key).and_then(Value::as_u64) {
            reopened[key] = json!(value + 1);
        }
    }
    reopened
}

fn validate_transaction(
    repository: &GitRepository,
    transaction: &UnsubmitTransaction,
    old_tip: Oid,
    parent: Oid,
) -> Result<(), UnsubmitError> {
    validate_unsubmit_transaction(repository, transaction, old_tip, parent)
        .map_err(UnsubmitError::Failed)
}

fn assert_target_at_parent(
    repository: &GitRepository,
    transaction: &UnsubmitTransaction,
    parent: Oid,
) -> Result<(), UnsubmitError> {
    let target = repository
        .resolve_reference(&transaction.target_ref)
        .map_err(git_error)?
        .target;
    if target != Some(parent) || repository.head_commit().map_err(git_error)? != parent {
        return Err(UnsubmitError::Failed(format!(
            "unsubmit target ref {} is not at parent {}",
            transaction.target_ref, parent
        )));
    }
    Ok(())
}

fn assert_worktree_matches_old_tip(
    repository: &GitRepository,
    transaction: &UnsubmitTransaction,
    old_tip: Oid,
) -> Result<(), UnsubmitError> {
    let _sample = crate::perf::sample("unsubmit:verify-worktree");
    let mut clean = crate::git_engine::WorktreeCleanSession::new(repository);
    for entry in &transaction.expected {
        let actual = repository
            .read_worktree_bytes(Path::new(&entry.path))
            .map_err(git_error)?
            .map(|bytes| clean.clean_worktree_form(Path::new(&entry.path), &bytes))
            .transpose()
            .map_err(git_error)?;
        let expected = entry
            .old_blob
            .as_deref()
            .map(Oid::from_str)
            .transpose()
            .map_err(|error| {
                UnsubmitError::Failed(format!("invalid old blob for {}: {error}", entry.path))
            })?
            .map(|oid| repository.read_blob(oid))
            .transpose()
            .map_err(git_error)?;
        if actual != expected {
            return Err(UnsubmitError::Failed(format!(
                "worktree path {} no longer matches old tip {}",
                entry.path, old_tip
            )));
        }
    }
    clean.finish().map_err(git_error)?;
    let expected_paths = transaction
        .expected
        .iter()
        .map(|expected| expected.path.as_str())
        .collect::<std::collections::HashSet<_>>();
    for entry in repository.worktree_status().map_err(git_error)? {
        if is_workspace_artifact(&entry.path)
            || crate::git_engine::is_nested_repository_entry(&entry.path)
            || expected_paths.contains(entry.path.as_str())
        {
            continue;
        }
        if !entry.staged.is_empty() || !entry.worktree.is_empty() || entry.conflicted {
            return Err(UnsubmitError::Failed(format!(
                "worktree or index changes block unsubmit recovery: {}",
                entry.path
            )));
        }
    }
    Ok(())
}

fn assert_index_matches_old_tip_or_parent(
    repository: &GitRepository,
    old_tip: Oid,
    parent: Oid,
) -> Result<(), UnsubmitError> {
    let _sample = crate::perf::sample("unsubmit:verify-index");
    let actual_tree = repository.write_tree().map_err(git_error)?;
    let old_tip_tree = repository.commit_tree_id(old_tip).map_err(git_error)?;
    if actual_tree == old_tip_tree {
        return Ok(());
    }
    let parent_tree = repository.commit_tree_id(parent).map_err(git_error)?;
    if actual_tree == parent_tree {
        return Ok(());
    }
    Err(UnsubmitError::Failed(
        "index changed while recovering unsubmit transaction".to_owned(),
    ))
}

fn assert_index_matches_parent(
    repository: &GitRepository,
    transaction: &UnsubmitTransaction,
    parent: Oid,
) -> Result<(), UnsubmitError> {
    let expected_tree = repository.commit_tree_id(parent).map_err(git_error)?;
    let actual_tree = repository.write_tree().map_err(git_error)?;
    if actual_tree != expected_tree {
        return Err(UnsubmitError::Failed(format!(
            "index no longer matches unsubmitted parent {} for operation {}",
            parent, transaction.operation_id
        )));
    }
    Ok(())
}

fn record_pending(
    pending: &mut crate::sidecar::PendingState,
    context: &UnsubmitContext,
    transaction: &UnsubmitTransaction,
) -> Result<(), UnsubmitError> {
    let _sample = crate::perf::sample("unsubmit:record-pending");
    if pending_matches(pending, transaction) {
        return Ok(());
    }
    let Some(changelist) = transaction.changelist.as_deref() else {
        if transaction.expected.is_empty()
            && pending
                .changelists
                .values()
                .all(|changelist| changelist.files.is_empty())
        {
            return Ok(());
        }
        return Err(UnsubmitError::Failed(
            "pending state does not match an empty unsubmit transaction".to_owned(),
        ));
    };
    if pending
        .changelists
        .values()
        .any(|changelist| !changelist.files.is_empty())
    {
        return Err(UnsubmitError::Failed(
            "pending state contains changes that do not belong to the unsubmit transaction"
                .to_owned(),
        ));
    }
    let timestamp = current_timestamp()?;
    pending.changelists.insert(
        changelist.to_owned(),
        PendingChangelist {
            description: format!("Unsubmit of {}.", transaction.old_tip),
            files: transaction
                .expected
                .iter()
                .map(|entry| opened_file(context, entry, &timestamp))
                .collect(),
            created_at: timestamp.clone(),
            updated_at: timestamp,
            blocks: None,
        },
    );
    Ok(())
}

fn assert_pending_matches(
    pending: &crate::sidecar::PendingState,
    transaction: &UnsubmitTransaction,
) -> Result<(), UnsubmitError> {
    if pending_matches(pending, transaction) {
        Ok(())
    } else {
        Err(UnsubmitError::Failed(
            "pending reconstruction is incomplete or contains unexpected paths".to_owned(),
        ))
    }
}

fn pending_matches(
    pending: &crate::sidecar::PendingState,
    transaction: &UnsubmitTransaction,
) -> bool {
    let Some(changelist) = transaction.changelist.as_deref() else {
        return transaction.expected.is_empty()
            && pending
                .changelists
                .values()
                .all(|changelist| changelist.files.is_empty());
    };
    if !pending.changelists.contains_key(changelist) {
        return false;
    }
    let mut actual = pending
        .changelists
        .iter()
        .flat_map(|(name, changelist)| {
            changelist
                .files
                .iter()
                .map(|file| (name.clone(), file.depot_path.clone(), file.action.clone()))
        })
        .collect::<Vec<_>>();
    actual.sort();
    let mut expected = transaction
        .expected
        .iter()
        .map(|entry| {
            (
                changelist.to_owned(),
                format!("//depot/{}", entry.path),
                entry.action.clone(),
            )
        })
        .collect::<Vec<_>>();
    expected.sort();
    actual == expected
}

fn parse_transaction_oid(value: &str, label: &str) -> Result<Oid, UnsubmitError> {
    parse_unsubmit_oid(value, label).map_err(UnsubmitError::Failed)
}

fn transaction_mode(transaction: &UnsubmitTransaction) -> UnsubmitMode {
    unsubmit_transaction_mode(transaction)
}

fn transaction_base_ref(transaction: &UnsubmitTransaction) -> Result<&str, UnsubmitError> {
    unsubmit_base_ref(transaction).map_err(UnsubmitError::Failed)
}

fn phase_at_least(current: TransactionPhase, required: TransactionPhase) -> bool {
    phase_rank(current) >= phase_rank(required)
}

fn phase_rank(phase: TransactionPhase) -> u8 {
    match phase {
        TransactionPhase::Prepared => 0,
        TransactionPhase::RefMoved => 1,
        TransactionPhase::IndexRestored => 2,
        TransactionPhase::PendingRecorded => 3,
        TransactionPhase::StateUpdated => 4,
        TransactionPhase::Complete => 5,
    }
}

fn derive_expected_paths(
    repository: &GitRepository,
    parent: Oid,
    old_tip: Oid,
) -> Result<Vec<ExpectedPath>, UnsubmitError> {
    derive_unsubmit_expected_paths(repository, parent, old_tip).map_err(UnsubmitError::Failed)
}

fn opened_file(context: &UnsubmitContext, entry: &ExpectedPath, timestamp: &str) -> OpenedFile {
    OpenedFile {
        workspace_path: context
            .repo_root
            .join(&entry.path)
            .to_string_lossy()
            .into_owned(),
        depot_path: format!("//depot/{}", entry.path),
        action: entry.action.clone(),
        file_type: entry.file_type.clone(),
        have_rev: entry.parent_blob.clone().unwrap_or_else(|| "0".to_owned()),
        opened_at: timestamp.to_owned(),
        auto: None,
        moved_from: None,
    }
}

pub(crate) fn validate_restart_transaction(
    repository: &GitRepository,
    path: &Path,
) -> Result<UnsubmitTransactionState, UnsubmitError> {
    validate_unsubmit_restart_transaction(repository, path).map_err(UnsubmitError::Failed)
}

pub(crate) fn inspect_unsubmit_transaction(
    path: &Path,
) -> Result<UnsubmitTransactionState, UnsubmitError> {
    inspect_unsubmit_marker(path).map_err(UnsubmitError::Failed)
}

fn read_transaction(path: &Path) -> Result<Option<UnsubmitTransaction>, UnsubmitError> {
    read_unsubmit_transaction(path).map_err(UnsubmitError::Failed)
}

fn write_transaction(path: &Path, transaction: &UnsubmitTransaction) -> Result<(), UnsubmitError> {
    sidecar::write_json_atomic(path, transaction)
        .map_err(|error| UnsubmitError::Failed(error.to_string()))
}

fn workspace_paths(repository: &GitRepository) -> Result<WorkspacePaths, UnsubmitError> {
    let root = repository.info().common_git_dir.parent().ok_or_else(|| {
        UnsubmitError::Failed("repository common Git directory has no parent".to_owned())
    })?;
    Ok(WorkspacePaths::new(root.join(".sd")))
}

fn current_timestamp() -> Result<String, UnsubmitError> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| UnsubmitError::Failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

fn git_error(error: GitRepositoryError) -> UnsubmitError {
    UnsubmitError::Failed(error.to_string())
}

fn is_workspace_artifact(path: &str) -> bool {
    path == ".sd" || path.starts_with(".sd/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use git2::{Repository, Signature};
    use serde_json::json;
    use std::fs;

    #[test]
    fn resume_accepts_parent_index_after_ref_moved() {
        let root =
            std::env::temp_dir().join(format!("soda-unsubmit-ref-moved-{}", uuid::Uuid::new_v4()));
        if root.exists() {
            fs::remove_dir_all(&root).required("remove existing ref-moved test repository");
        }
        fs::create_dir_all(&root).required("create ref-moved test repository");
        let git = Repository::init(&root).required("initialize ref-moved test repository");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("create signature");

        fs::write(root.join("tracked.txt"), b"parent").required("write parent file");
        let mut index = git.index().required("open parent index");
        index
            .add_path(std::path::Path::new("tracked.txt"))
            .required("stage parent file");
        let parent_tree = index.write_tree().required("write parent tree");
        let tree = git.find_tree(parent_tree).required("find parent tree");
        let parent = git
            .commit(Some("HEAD"), &signature, &signature, "parent", &tree, &[])
            .required("create parent commit");

        fs::write(root.join("tracked.txt"), b"old-tip").required("write old-tip file");
        let mut index = git.index().required("open old-tip index");
        index
            .add_path(std::path::Path::new("tracked.txt"))
            .required("stage old-tip file");
        let old_tree = index.write_tree().required("write old-tip tree");
        let tree = git.find_tree(old_tree).required("find old-tip tree");
        let parent_commit = git.find_commit(parent).required("find parent commit");
        let old_tip = git
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "old tip",
                &tree,
                &[&parent_commit],
            )
            .required("create old-tip commit");
        fs::write(root.join("tracked.txt"), b"third").required("write third index file");
        let mut third_index = git.index().required("open third index");
        third_index
            .add_path(std::path::Path::new("tracked.txt"))
            .required("stage third file");
        let third_tree = third_index.write_tree().required("write third tree");
        let third_tree_object = git.find_tree(third_tree).required("find third tree");
        let old_tip_commit = git.find_commit(old_tip).required("find old-tip commit");
        git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "third tree",
            &third_tree_object,
            &[&old_tip_commit],
        )
        .required("create third commit");

        drop(tree);
        drop(index);
        let repository = crate::git_engine::GitRepository::discover(&root)
            .required("discover ref-moved repository");
        let parent_tree = repository
            .commit_tree_id(parent)
            .required("read parent tree");
        repository
            .read_tree(parent_tree)
            .required("restore parent index");
        assert_index_matches_old_tip_or_parent(&repository, old_tip, parent)
            .required("accept parent index after ref moved");

        repository
            .read_tree(third_tree)
            .required("restore third index");
        let error = assert_index_matches_old_tip_or_parent(&repository, old_tip, parent)
            .expect_err("reject a third index tree");
        assert!(matches!(error, UnsubmitError::Failed(_)));

        fs::remove_dir_all(root).required("cleanup ref-moved test repository");
    }

    #[test]
    fn range_transaction_serializes_with_the_shared_recovery_schema() {
        let transaction = UnsubmitTransaction {
            version: RANGE_TRANSACTION_VERSION,
            mode: Some(UnsubmitMode::Range),
            operation_id: "operation".to_owned(),
            target_ref: "refs/heads/main".to_owned(),
            stream: None,
            old_tip: "1111111111111111111111111111111111111111".to_owned(),
            parent: None,
            base: Some("2222222222222222222222222222222222222222".to_owned()),
            expected: Vec::new(),
            changelist: None,
            removed_commits: 2,
            recovery_ref: "refs/sd/recovery/unsubmit/operation".to_owned(),
            phase: TransactionPhase::Prepared,
            created_at: "created".to_owned(),
            updated_at: "updated".to_owned(),
        };
        let value = serde_json::to_value(transaction).required("serialize range transaction");

        assert_eq!(
            value,
            json!({
                "version": 2,
                "mode": "range",
                "operationId": "operation",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "1111111111111111111111111111111111111111",
                "base": "2222222222222222222222222222222222222222",
                "expected": [],
                "changelist": null,
                "removedCommits": 2,
                "recoveryRef": "refs/sd/recovery/unsubmit/operation",
                "phase": "prepared",
                "createdAt": "created",
                "updatedAt": "updated",
            })
        );
    }

    #[test]
    fn single_transaction_serializes_with_the_shared_v1_schema() {
        let transaction = UnsubmitTransaction {
            version: TRANSACTION_VERSION,
            mode: None,
            operation_id: "operation".to_owned(),
            target_ref: "refs/heads/main".to_owned(),
            stream: None,
            old_tip: "1111111111111111111111111111111111111111".to_owned(),
            parent: Some("2222222222222222222222222222222222222222".to_owned()),
            base: None,
            expected: Vec::new(),
            changelist: Some("unsubmit-operation".to_owned()),
            removed_commits: 0,
            recovery_ref: "refs/sd/recovery/unsubmit/operation".to_owned(),
            phase: TransactionPhase::Prepared,
            created_at: "created".to_owned(),
            updated_at: "updated".to_owned(),
        };
        let value = serde_json::to_value(transaction).required("serialize single transaction");

        assert_eq!(
            value,
            json!({
                "version": 1,
                "operationId": "operation",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "1111111111111111111111111111111111111111",
                "parent": "2222222222222222222222222222222222222222",
                "expected": [],
                "changelist": "unsubmit-operation",
                "recoveryRef": "refs/sd/recovery/unsubmit/operation",
                "phase": "prepared",
                "createdAt": "created",
                "updatedAt": "updated",
            })
        );
    }

    #[test]
    fn transaction_reader_accepts_the_shared_v1_and_v2_shapes() {
        let v1 = json!({
            "version": 1,
            "operationId": "single-operation",
            "targetRef": "refs/heads/main",
            "stream": null,
            "oldTip": "1111111111111111111111111111111111111111",
            "parent": "2222222222222222222222222222222222222222",
            "expected": [],
            "changelist": "unsubmit-single-operation",
            "recoveryRef": "refs/sd/recovery/unsubmit/single-operation",
            "phase": "prepared",
            "createdAt": "created",
            "updatedAt": "updated",
        });
        let v2 = json!({
            "version": 2,
            "operationId": "range-operation",
            "mode": "range",
            "base": "2222222222222222222222222222222222222222",
            "removedCommits": 2,
            "expected": [],
            "changelist": null,
            "recoveryRef": "refs/sd/recovery/unsubmit/range-operation",
            "targetRef": "refs/heads/main",
            "stream": null,
            "oldTip": "1111111111111111111111111111111111111111",
            "phase": "prepared",
            "createdAt": "created",
            "updatedAt": "updated",
        });

        let v1: UnsubmitTransaction =
            serde_json::from_value(v1).required("parse shared version-1 transaction");
        let v2: UnsubmitTransaction =
            serde_json::from_value(v2).required("parse shared version-2 transaction");
        validate_transaction_shape(&v1).required("validate shared version-1 transaction");
        validate_transaction_shape(&v2).required("validate shared version-2 transaction");
        assert_eq!(transaction_mode(&v1), UnsubmitMode::Single);
        assert_eq!(
            transaction_base_ref(&v1).required("read version-1 base"),
            "2222222222222222222222222222222222222222"
        );
        assert_eq!(transaction_mode(&v2), UnsubmitMode::Range);
        assert_eq!(
            transaction_base_ref(&v2).required("read version-2 base"),
            "2222222222222222222222222222222222222222"
        );
    }

    #[test]
    fn transaction_inspector_classifies_complete_active_and_missing_receipts() {
        let root =
            std::env::temp_dir().join(format!("soda-unsubmit-state-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create lifecycle test directory");

        let complete_v1 = root.join("complete-v1.json");
        fs::write(
            &complete_v1,
            serde_json::to_vec(&json!({
                "version": 1,
                "operationId": "complete-v1",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "1111111111111111111111111111111111111111",
                "parent": "2222222222222222222222222222222222222222",
                "expected": [],
                "recoveryRef": "refs/sd/recovery/unsubmit/complete-v1",
                "phase": "complete",
                "createdAt": "created",
                "updatedAt": "updated",
            }))
            .required("serialize complete v1 receipt"),
        )
        .required("write complete v1 receipt");
        assert_eq!(
            inspect_unsubmit_transaction(&complete_v1).required("inspect complete v1 receipt"),
            UnsubmitTransactionState::Complete
        );

        let complete_v2 = root.join("complete-v2.json");
        fs::write(
            &complete_v2,
            serde_json::to_vec(&json!({
                "version": 2,
                "mode": "range",
                "operationId": "complete-v2",
                "base": "2222222222222222222222222222222222222222",
                "removedCommits": 2,
                "expected": [],
                "recoveryRef": "refs/sd/recovery/unsubmit/complete-v2",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "1111111111111111111111111111111111111111",
                "phase": "complete",
                "createdAt": "created",
                "updatedAt": "updated",
            }))
            .required("serialize complete v2 receipt"),
        )
        .required("write complete v2 receipt");
        assert_eq!(
            inspect_unsubmit_transaction(&complete_v2).required("inspect complete v2 receipt"),
            UnsubmitTransactionState::Complete
        );

        let active = root.join("active.json");
        fs::write(
            &active,
            serde_json::to_vec(&json!({
                "version": 2,
                "mode": "range",
                "operationId": "active",
                "base": "2222222222222222222222222222222222222222",
                "removedCommits": 1,
                "expected": [],
                "recoveryRef": "refs/sd/recovery/unsubmit/active",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "1111111111111111111111111111111111111111",
                "phase": "prepared",
                "createdAt": "created",
                "updatedAt": "updated",
            }))
            .required("serialize active receipt"),
        )
        .required("write active receipt");
        assert_eq!(
            inspect_unsubmit_transaction(&active).required("inspect active receipt"),
            UnsubmitTransactionState::Active
        );

        assert_eq!(
            inspect_unsubmit_transaction(&root.join("missing.json"))
                .required("inspect missing receipt"),
            UnsubmitTransactionState::Missing
        );

        let malformed = root.join("malformed.json");
        fs::write(
            &malformed,
            serde_json::to_vec(&json!({
                "version": 2,
                "mode": "range",
                "operationId": "",
                "base": "2222222222222222222222222222222222222222",
                "removedCommits": 1,
                "expected": [],
                "recoveryRef": "refs/sd/recovery/unsubmit/malformed",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "1111111111111111111111111111111111111111",
                "phase": "complete",
                "createdAt": "created",
                "updatedAt": "updated",
            }))
            .required("serialize malformed complete receipt"),
        )
        .required("write malformed complete receipt");
        assert!(inspect_unsubmit_transaction(&malformed)
            .expect_err("malformed complete receipt must remain strict")
            .to_string()
            .contains("invalid recovery metadata"));

        let invalid_oid = root.join("invalid-oid.json");
        fs::write(
            &invalid_oid,
            serde_json::to_vec(&json!({
                "version": 2,
                "mode": "range",
                "operationId": "invalid-oid",
                "base": "2222222222222222222222222222222222222222",
                "removedCommits": 1,
                "expected": [],
                "recoveryRef": "refs/sd/recovery/unsubmit/invalid-oid",
                "targetRef": "refs/heads/main",
                "stream": null,
                "oldTip": "not-an-oid",
                "phase": "complete",
                "createdAt": "created",
                "updatedAt": "updated",
            }))
            .required("serialize invalid-old-tip complete receipt"),
        )
        .required("write invalid-old-tip complete receipt");
        assert!(inspect_unsubmit_transaction(&invalid_oid)
            .expect_err("invalid old tip must remain strict")
            .to_string()
            .contains("invalid old tip"));

        fs::remove_dir_all(root).required("cleanup lifecycle test directory");
    }

    #[test]
    fn unsubmit_locks_active_worktree_and_target_ref_narrowly() {
        use crate::test_support::RequiredErr;

        let root =
            std::env::temp_dir().join(format!("soda-unsubmit-lock-scope-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create unsubmit repo dir");
        let raw_repo = git2::Repository::init(&root).required("init unsubmit repo");
        let sig = git2::Signature::now("Marcus Markiewicz", "marcus@example.com")
            .required("git signature");
        let write_commit = |name: &str, content: &str, parents: &[&git2::Commit<'_>]| {
            fs::write(root.join(name), content).required("write repo file");
            let mut index = raw_repo.index().required("open index");
            index.add_path(Path::new(name)).required("stage file");
            index.write().required("write index");
            let tree_id = index.write_tree().required("write tree");
            let tree = raw_repo.find_tree(tree_id).required("find tree");
            raw_repo
                .commit(Some("HEAD"), &sig, &sig, name, &tree, parents)
                .required("create commit")
        };
        let first_oid = write_commit("a.txt", "first\n", &[]);
        let first_commit = raw_repo
            .find_commit(first_oid)
            .required("find first commit");
        let _second_oid = write_commit("b.txt", "second\n", &[&first_commit]);
        drop(first_commit);
        drop(raw_repo);

        crate::workspace_init::initialize(&root, "2026-01-01T00:00:00Z")
            .required("initialize soda workspace");
        let workspace_context = crate::workspace_init::cli_workspace_for_transaction_recovery(
            &root,
            "2026-01-01T00:00:00Z",
        )
        .required("open workspace context");
        let workspace = super::workspace_paths(&workspace_context.repository).required("paths");
        let target_ref = workspace_context
            .repository
            .info()
            .head_name
            .clone()
            .required("active branch ref");
        let context = super::UnsubmitContext {
            repo_root: workspace_context.repo_root.clone(),
            workspace,
            worktree: workspace_context.worktree.clone(),
            session: workspace_context,
            event_id: uuid::Uuid::new_v4().to_string(),
        };
        let fast = locks::LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

        // Holding the active worktree lock must block unsubmit.
        let mut wt_guard = locks::acquire_resource(
            &locks::LockResource::worktree(context.workspace.root(), &context.worktree),
            fast.clone(),
        )
        .required("hold active worktree lock");
        let wt_err = super::run_unsubmit_guarded(
            &context,
            "2026-01-01T00:00:01Z",
            UnsubmitMode::Single,
            true,
            fast.clone(),
        )
        .required_err("unsubmit must contend on active worktree lock");
        assert!(matches!(wt_err, UnsubmitError::Failed(_)));
        wt_guard.release().required("release active worktree lock");

        // Holding the active target ref lock must block unsubmit.
        let mut ref_guard = locks::acquire_resource(
            &locks::LockResource::repo_ref(context.workspace.root(), &target_ref),
            fast.clone(),
        )
        .required("hold target ref lock");
        let ref_err = super::run_unsubmit_guarded(
            &context,
            "2026-01-01T00:00:02Z",
            UnsubmitMode::Single,
            true,
            fast.clone(),
        )
        .required_err("unsubmit must contend on active target ref lock");
        assert!(matches!(ref_err, UnsubmitError::Failed(_)));
        ref_guard.release().required("release target ref lock");

        // Holding a different worktree lock and a different ref lock must NOT block unsubmit.
        let mut other_wt = locks::acquire_resource(
            &locks::LockResource::worktree(context.workspace.root(), "side-worktree"),
            fast.clone(),
        )
        .required("hold unrelated worktree lock");
        let mut other_ref = locks::acquire_resource(
            &locks::LockResource::repo_ref(context.workspace.root(), "refs/heads/unrelated"),
            fast.clone(),
        )
        .required("hold unrelated ref lock");
        let preview = super::run_unsubmit_guarded(
            &context,
            "2026-01-01T00:00:03Z",
            UnsubmitMode::Single,
            true,
            fast,
        )
        .required("unrelated worktree and ref locks must not block unsubmit");
        assert_eq!(preview["reopened"]["total"], json!(1));
        other_ref.release().required("release unrelated ref lock");
        other_wt
            .release()
            .required("release unrelated worktree lock");

        fs::remove_dir_all(root).required("cleanup unsubmit lock test repo");
    }

    #[test]
    fn unsubmit_rediscovers_head_after_branch_switch_under_worktree_lock() {
        let root = std::env::temp_dir().join(format!(
            "soda-unsubmit-branch-switch-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).required("create unsubmit branch-switch repo dir");
        let raw_repo = git2::Repository::init(&root).required("init unsubmit repo");
        let sig = git2::Signature::now("Marcus Markiewicz", "marcus@example.com")
            .required("git signature");
        let write_commit = |name: &str, content: &str, parents: &[&git2::Commit<'_>]| {
            fs::write(root.join(name), content).required("write repo file");
            let mut index = raw_repo.index().required("open index");
            index.add_path(Path::new(name)).required("stage file");
            index.write().required("write index");
            let tree_id = index.write_tree().required("write tree");
            let tree = raw_repo.find_tree(tree_id).required("find tree");
            raw_repo
                .commit(Some("HEAD"), &sig, &sig, name, &tree, parents)
                .required("create commit")
        };
        let first_oid = write_commit("a.txt", "first\n", &[]);
        let first_commit = raw_repo
            .find_commit(first_oid)
            .required("find first commit");
        let second_oid = write_commit("b.txt", "second\n", &[&first_commit]);
        let second_commit = raw_repo
            .find_commit(second_oid)
            .required("find second commit");
        let original_ref = raw_repo
            .head()
            .required("read initial HEAD")
            .name()
            .required("initial branch name")
            .to_owned();
        raw_repo
            .branch("switched", &second_commit, false)
            .required("create switched branch at same commit");
        drop(second_commit);
        drop(first_commit);
        drop(raw_repo);

        crate::workspace_init::initialize(&root, "2026-01-01T00:00:00Z")
            .required("initialize soda workspace");
        let workspace_context = crate::workspace_init::cli_workspace_for_transaction_recovery(
            &root,
            "2026-01-01T00:00:00Z",
        )
        .required("open workspace context before branch switch");
        let workspace = super::workspace_paths(&workspace_context.repository).required("paths");
        let context = super::UnsubmitContext {
            repo_root: workspace_context.repo_root.clone(),
            workspace,
            worktree: workspace_context.worktree.clone(),
            session: workspace_context,
            event_id: uuid::Uuid::new_v4().to_string(),
        };

        // Hold the active worktree lock so unsubmit waits while HEAD switches from
        // `original_ref` to `refs/heads/switched` pointing at the same commit.
        let mut wt_guard = locks::acquire_resource(
            &locks::LockResource::worktree(context.workspace.root(), &context.worktree),
            locks::LockOptions::default(),
        )
        .required("hold active worktree lock");
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).required("signal worker started");
            super::run_unsubmit_guarded(
                &context,
                "2026-01-01T00:00:01Z",
                UnsubmitMode::Single,
                false,
                locks::LockOptions::default(),
            )
        });
        started_rx.recv().required("wait for worker start");

        let switch_repo = git2::Repository::open(&root).required("reopen repo for branch switch");
        switch_repo
            .set_head("refs/heads/switched")
            .required("switch HEAD to refs/heads/switched");
        drop(switch_repo);
        wt_guard.release().required("release active worktree lock");

        let result = worker
            .join()
            .required("unsubmit worker thread must not panic")
            .required("unsubmit must succeed against switched HEAD");
        assert_eq!(result["reopened"]["total"], json!(1));

        let verify_repo = git2::Repository::open(&root).required("reopen repo to verify refs");
        let original_after = verify_repo
            .find_reference(&original_ref)
            .required("read original ref")
            .target()
            .required("original ref target");
        let switched_after = verify_repo
            .find_reference("refs/heads/switched")
            .required("read switched ref")
            .target()
            .required("switched ref target");
        assert_eq!(
            original_after, second_oid,
            "original branch must remain untouched after HEAD switched before lock acquisition"
        );
        assert_eq!(
            switched_after, first_oid,
            "active switched branch must be rewound to parent commit"
        );
        drop(verify_repo);

        fs::remove_dir_all(root).required("cleanup branch-switch test repo");
    }
}
