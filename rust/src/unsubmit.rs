use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use git2::{Delta, Oid};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::locks::{self, GuardedError};
use crate::sidecar::{self, OpenedFile, PendingChangelist, WorkspaceState, STATE_VERSION};
use crate::workspace::default_pending_state;
use crate::workspace_init::cli_workspace;
use crate::workspace_paths::WorkspacePaths;

const TRANSACTION_VERSION: u32 = 1;
const RECOVERY_REF_PREFIX: &str = "refs/sd/recovery/unsubmit/";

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

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ExpectedPath {
    path: String,
    action: String,
    #[serde(rename = "oldBlob")]
    old_blob: Option<String>,
    #[serde(rename = "parentBlob")]
    parent_blob: Option<String>,
    #[serde(rename = "type")]
    file_type: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum TransactionPhase {
    Prepared,
    RefMoved,
    IndexRestored,
    PendingRecorded,
    StateUpdated,
    Complete,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UnsubmitTransaction {
    version: u32,
    #[serde(rename = "operationId")]
    operation_id: String,
    #[serde(rename = "targetRef")]
    target_ref: String,
    stream: Option<String>,
    #[serde(rename = "oldTip")]
    old_tip: String,
    parent: String,
    expected: Vec<ExpectedPath>,
    changelist: String,
    #[serde(rename = "recoveryRef")]
    recovery_ref: String,
    phase: TransactionPhase,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "updatedAt")]
    updated_at: String,
}

#[derive(Debug)]
struct UnsubmitContext {
    repo_root: PathBuf,
    workspace: WorkspacePaths,
    worktree: String,
}

pub fn run(args: &[String], repo_root: &Path) -> Result<Value, UnsubmitError> {
    if args == ["-a"] {
        return Err(UnsubmitError::Invalid(
            "unsubmit range mode is not implemented in this native slice".to_owned(),
        ));
    }
    if !args.is_empty() {
        return Err(UnsubmitError::Invalid("usage: unsubmit".to_owned()));
    }

    let timestamp = current_timestamp()?;
    let workspace_context = cli_workspace(repo_root, timestamp.clone())
        .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
    let workspace = workspace_paths(&workspace_context.repository)?;
    let context = UnsubmitContext {
        repo_root: workspace_context.repo_root,
        workspace,
        worktree: workspace_context.worktree,
    };
    let repository = workspace_context.repository;
    let lock_path = context.workspace.unsubmit_guard_dir();

    locks::run_guarded(lock_path, locks::LockOptions::default(), || {
        run_locked(&repository, &context, &timestamp)
    })
    .map_err(|error: GuardedError<UnsubmitError>| UnsubmitError::Failed(error.to_string()))
}

fn run_locked(
    repository: &GitRepository,
    context: &UnsubmitContext,
    timestamp: &str,
) -> Result<Value, UnsubmitError> {
    let merge_path = context.workspace.merge_transaction_path(&context.worktree);
    if fs::metadata(&merge_path).is_ok() {
        return Err(UnsubmitError::Failed(
            "a merge transaction is in progress; unsubmit is blocked".to_owned(),
        ));
    }

    let transaction_path = context
        .workspace
        .unsubmit_transaction_path(&context.worktree);
    if let Some(transaction) = read_transaction(&transaction_path)? {
        return resume_transaction(repository, context, &transaction_path, transaction);
    }

    if repository.info().detached {
        return Err(UnsubmitError::Failed(
            "cannot unsubmit detached HEAD outside a named Soda stream".to_owned(),
        ));
    }
    if repository.info().state != crate::git_engine::RepositoryState::Clean {
        return Err(UnsubmitError::Failed(
            "a repository operation is in progress; unsubmit is blocked".to_owned(),
        ));
    }
    let target_ref =
        repository.info().head_name.clone().ok_or_else(|| {
            UnsubmitError::Failed("cannot identify the active branch ref".to_owned())
        })?;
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
            !is_workspace_artifact(path)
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
    let operation_id = Uuid::new_v4().to_string();
    let recovery_ref = format!("{RECOVERY_REF_PREFIX}{operation_id}");
    let changelist = format!("unsubmit-{operation_id}");
    repository
        .update_reference(&recovery_ref, old_tip)
        .map_err(git_error)?;

    let transaction = UnsubmitTransaction {
        version: TRANSACTION_VERSION,
        operation_id,
        target_ref,
        stream: None,
        old_tip: old_tip.to_string(),
        parent: parent.to_string(),
        expected,
        changelist,
        recovery_ref,
        phase: TransactionPhase::Prepared,
        created_at: timestamp.to_owned(),
        updated_at: timestamp.to_owned(),
    };
    write_transaction(&transaction_path, &transaction)?;
    resume_transaction(repository, context, &transaction_path, transaction)
}

fn resume_transaction(
    repository: &GitRepository,
    context: &UnsubmitContext,
    transaction_path: &Path,
    mut transaction: UnsubmitTransaction,
) -> Result<Value, UnsubmitError> {
    let old_tip = parse_transaction_oid(&transaction.old_tip, "old tip")?;
    let parent = parse_transaction_oid(&transaction.parent, "parent")?;
    validate_transaction(repository, &transaction, old_tip, parent)?;
    assert_worktree_matches_old_tip(repository, &transaction, old_tip)?;
    if !phase_at_least(transaction.phase, TransactionPhase::IndexRestored) {
        assert_index_matches_old_tip(repository, old_tip)?;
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
        transaction.phase = TransactionPhase::RefMoved;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else {
        assert_target_at_parent(repository, &transaction, parent)?;
    }

    if !phase_at_least(transaction.phase, TransactionPhase::IndexRestored) {
        assert_worktree_matches_old_tip(repository, &transaction, old_tip)?;
        assert_index_matches_old_tip(repository, old_tip)?;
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
        sidecar::write_pending(&pending_path, &pending)
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
        transaction.phase = TransactionPhase::PendingRecorded;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else {
        assert_pending_matches(&pending, &transaction)?;
    }

    let state_path = context.workspace.state_path(&context.worktree);
    let mut state = sidecar::read_state(
        &state_path,
        WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        },
    )
    .value;
    if !phase_at_least(transaction.phase, TransactionPhase::StateUpdated) {
        if state
            .last_known_head
            .as_deref()
            .is_some_and(|head| head != transaction.old_tip && head != transaction.parent)
        {
            return Err(UnsubmitError::Failed(
                "workspace state does not match the unsubmit transaction".to_owned(),
            ));
        }
        state.last_known_head = Some(transaction.parent.clone());
        state.last_reconcile_at = Some(current_timestamp()?);
        sidecar::write_state(&state_path, &state)
            .map_err(|error| UnsubmitError::Failed(error.to_string()))?;
        transaction.phase = TransactionPhase::StateUpdated;
        transaction.updated_at = current_timestamp()?;
        write_transaction(transaction_path, &transaction)?;
    } else if state.last_known_head.as_deref() != Some(transaction.parent.as_str()) {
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

    let mut reopened = json!({
        "add": 0,
        "edit": 0,
        "delete": 0,
        "total": transaction.expected.len(),
    });
    for entry in &transaction.expected {
        let key = entry.action.as_str();
        if let Some(value) = reopened.get(key).and_then(Value::as_u64) {
            reopened[key] = json!(value + 1);
        }
    }
    Ok(json!({
        "operationId": transaction.operation_id,
        "oldTip": transaction.old_tip,
        "newTip": transaction.parent,
        "parent": transaction.parent,
        "changelist": transaction.changelist,
        "recoveryRef": transaction.recovery_ref,
        "reopened": reopened,
    }))
}

fn validate_transaction(
    repository: &GitRepository,
    transaction: &UnsubmitTransaction,
    old_tip: Oid,
    parent: Oid,
) -> Result<(), UnsubmitError> {
    if transaction.stream.is_some() {
        return Err(UnsubmitError::Failed(
            "named-stream unsubmit recovery is not implemented in this native slice".to_owned(),
        ));
    }
    if repository.info().detached {
        return Err(UnsubmitError::Failed(
            "cannot resume unsubmit on detached HEAD outside a named Soda stream".to_owned(),
        ));
    }
    if repository.info().state != crate::git_engine::RepositoryState::Clean {
        return Err(UnsubmitError::Failed(
            "a repository operation is in progress; unsubmit recovery is blocked".to_owned(),
        ));
    }
    let target_ref =
        repository.info().head_name.clone().ok_or_else(|| {
            UnsubmitError::Failed("cannot identify the active branch ref".to_owned())
        })?;
    if target_ref != transaction.target_ref {
        return Err(UnsubmitError::Failed(format!(
            "unsubmit transaction targets {}, but HEAD is on {target_ref}",
            transaction.target_ref
        )));
    }
    let head = repository.head_commit().map_err(git_error)?;
    let active_target = repository
        .resolve_reference(&transaction.target_ref)
        .map_err(git_error)?
        .target;
    if !matches!(active_target, Some(target) if target == old_tip || target == parent)
        || !matches!(head, current if current == old_tip || current == parent)
        || active_target != Some(head)
    {
        return Err(UnsubmitError::Failed(format!(
            "unsubmit transaction target {} drifted from {} or {}",
            transaction.target_ref, old_tip, parent
        )));
    }
    let recovery_target = repository
        .resolve_reference(&transaction.recovery_ref)
        .map_err(git_error)?
        .target;
    if recovery_target != Some(old_tip) {
        return Err(UnsubmitError::Failed(format!(
            "unsubmit recovery ref {} does not point at {}",
            transaction.recovery_ref, old_tip
        )));
    }
    let parents = repository.commit_parents(old_tip).map_err(git_error)?;
    if parents != [parent] {
        return Err(UnsubmitError::Failed(format!(
            "unsubmit transaction parent does not match the single parent of {}",
            old_tip
        )));
    }
    if transaction.recovery_ref != format!("{RECOVERY_REF_PREFIX}{}", transaction.operation_id)
        || transaction.changelist != format!("unsubmit-{}", transaction.operation_id)
    {
        return Err(UnsubmitError::Failed(
            "unsubmit transaction metadata does not match its operation id".to_owned(),
        ));
    }
    let expected = derive_expected_paths(repository, parent, old_tip)?;
    if expected != transaction.expected {
        return Err(UnsubmitError::Failed(
            "unsubmit transaction path expectations do not match repository history".to_owned(),
        ));
    }
    let published = repository
        .remote_branches_containing(old_tip)
        .map_err(git_error)?;
    if let Some(remote) = published.first() {
        return Err(UnsubmitError::Failed(format!(
            "cannot resume unsubmit {old_tip}; it is published or reachable from {remote}"
        )));
    }
    Ok(())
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
    for entry in &transaction.expected {
        let actual = repository
            .read_worktree_bytes(Path::new(&entry.path))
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
    for entry in repository.worktree_status().map_err(git_error)? {
        if is_workspace_artifact(&entry.path)
            || transaction
                .expected
                .iter()
                .any(|expected| expected.path == entry.path)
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

fn assert_index_matches_old_tip(
    repository: &GitRepository,
    old_tip: Oid,
) -> Result<(), UnsubmitError> {
    let expected_tree = repository.commit_tree_id(old_tip).map_err(git_error)?;
    let actual_tree = repository.write_tree().map_err(git_error)?;
    if actual_tree != expected_tree {
        return Err(UnsubmitError::Failed(
            "index changed while recovering unsubmit transaction".to_owned(),
        ));
    }
    Ok(())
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
    if pending_matches(pending, transaction) {
        return Ok(());
    }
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
        transaction.changelist.clone(),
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
    if !pending.changelists.contains_key(&transaction.changelist) {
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
                transaction.changelist.clone(),
                format!("//depot/{}", entry.path),
                entry.action.clone(),
            )
        })
        .collect::<Vec<_>>();
    expected.sort();
    actual == expected
}

fn parse_transaction_oid(value: &str, label: &str) -> Result<Oid, UnsubmitError> {
    Oid::from_str(value)
        .map_err(|error| UnsubmitError::Failed(format!("invalid transaction {label}: {error}")))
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
    repository
        .diff_commits(parent, old_tip)
        .map_err(git_error)?
        .into_iter()
        .map(|entry| {
            let (path, action) = match entry.status {
                Delta::Added => (
                    entry.new_path.ok_or_else(|| {
                        UnsubmitError::Failed("added diff is missing its path".to_owned())
                    })?,
                    "add",
                ),
                Delta::Deleted => (
                    entry.old_path.ok_or_else(|| {
                        UnsubmitError::Failed("deleted diff is missing its path".to_owned())
                    })?,
                    "delete",
                ),
                Delta::Modified | Delta::Typechange => (
                    entry.new_path.or(entry.old_path).ok_or_else(|| {
                        UnsubmitError::Failed("modified diff is missing its path".to_owned())
                    })?,
                    "edit",
                ),
                status => {
                    return Err(UnsubmitError::Failed(format!(
                        "unsupported unsubmit diff status {status:?}"
                    )))
                }
            };
            let old_blob = repository
                .lookup_blob_at(old_tip, Path::new(&path))
                .map_err(git_error)?
                .map(|oid| oid.to_string());
            let parent_blob = repository
                .lookup_blob_at(parent, Path::new(&path))
                .map_err(git_error)?
                .map(|oid| oid.to_string());
            let valid = match action {
                "add" => old_blob.is_some() && parent_blob.is_none(),
                "delete" => old_blob.is_none() && parent_blob.is_some(),
                _ => old_blob.is_some() && parent_blob.is_some(),
            };
            if !valid {
                return Err(UnsubmitError::Failed(format!(
                    "inconsistent {action} tree delta for {path}"
                )));
            }
            Ok(ExpectedPath {
                path,
                action: action.to_owned(),
                old_blob,
                parent_blob,
                file_type: "text".to_owned(),
            })
        })
        .collect()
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
    }
}

fn read_transaction(path: &Path) -> Result<Option<UnsubmitTransaction>, UnsubmitError> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(UnsubmitError::Failed(format!(
                "could not read unsubmit transaction {}: {error}",
                path.display()
            )))
        }
    };
    let value: Value = serde_json::from_str(&contents).map_err(|error| {
        UnsubmitError::Failed(format!(
            "could not parse unsubmit transaction {}: {error}",
            path.display()
        ))
    })?;
    let version = value
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            UnsubmitError::Failed(format!(
                "unsubmit transaction {} has no numeric version",
                path.display()
            ))
        })?;
    if version != u64::from(TRANSACTION_VERSION) {
        return Err(UnsubmitError::Failed(format!(
            "unsupported unsubmit transaction version {version} at {}",
            path.display()
        )));
    }
    serde_json::from_value(value).map(Some).map_err(|error| {
        UnsubmitError::Failed(format!(
            "could not validate unsubmit transaction {}: {error}",
            path.display()
        ))
    })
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
