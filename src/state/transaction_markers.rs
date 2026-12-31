use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use git2::{Delta, Oid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::conflicts::{self, CarriedConflictStore};
use crate::git_engine::GitRepository;
use crate::sidecar;
use crate::workspace_paths::WorkspacePaths;

pub(crate) const MERGE_TRANSACTION_VERSION: u32 = 2;
pub(crate) const MERGE_TRANSACTION_RESOLUTION_VERSION: u32 = 3;
pub(crate) const STREAM_REF_PREFIX: &str = "refs/sd/streams/";
pub(crate) const UNSUBMIT_TRANSACTION_VERSION: u32 = 1;
pub(crate) const UNSUBMIT_RANGE_TRANSACTION_VERSION: u32 = 2;
pub(crate) const UNSUBMIT_RECOVERY_REF_PREFIX: &str = "refs/sd/recovery/unsubmit/";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplayPhase {
    Applying,
    Presenting,
    Resolving,
    Restoring,
    Publishing,
    Aborting,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidequestReplay {
    pub entry_id: String,
    pub original_base: String,
    pub onto: String,
    pub tip: String,
    /// Your commit that stopped on a conflict.
    pub commit: Option<String>,
    pub completed: usize,
    pub phase: ReplayPhase,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MergeTransaction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<SidequestReplay>,
    pub version: u32,
    pub id: String,
    pub origin: String,
    #[serde(rename = "mineCommit")]
    pub mine_commit: String,
    #[serde(rename = "otherCommit")]
    pub other_commit: String,
    pub base: String,
    #[serde(rename = "partialTree")]
    pub partial_tree: String,
    #[serde(rename = "conflictPaths")]
    pub conflict_paths: Vec<String>,
    #[serde(
        rename = "resolutionPaths",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub resolution_paths: Vec<String>,
    #[serde(rename = "targetRef")]
    pub target_ref: String,
    #[serde(rename = "sourceStream", skip_serializing_if = "Option::is_none")]
    pub source_stream: Option<String>,
    #[serde(rename = "touchedPaths", default)]
    pub touched_paths: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(
        rename = "sidequestName",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub sidequest_name: Option<String>,
    /// The remote that still needs a push when the merge is complete. Only `sd sync` sets it, and
    /// no command pushes because of it.
    #[serde(
        rename = "publishRemote",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub publish_remote: Option<String>,
}

impl MergeTransaction {
    pub(crate) fn accepted_paths(&self) -> Vec<String> {
        self.conflict_paths
            .iter()
            .chain(&self.resolution_paths)
            .cloned()
            .collect()
    }
}

pub(crate) fn read_merge_transaction(path: &Path) -> Result<Option<MergeTransaction>, String> {
    let fallback = MergeTransaction {
        replay: None,
        version: MERGE_TRANSACTION_VERSION,
        id: String::new(),
        origin: String::new(),
        mine_commit: String::new(),
        other_commit: String::new(),
        base: String::new(),
        partial_tree: String::new(),
        conflict_paths: Vec::new(),
        resolution_paths: Vec::new(),
        target_ref: String::new(),
        source_stream: None,
        touched_paths: Vec::new(),
        created_at: String::new(),
        sidequest_name: None,
        publish_remote: None,
    };
    let (transaction, existed) =
        sidecar::read_json_strict(path, fallback).map_err(|error| {
            let error = error.to_string();
            if error.contains("missing field `mineCommit`") {
                format!("{error}. An older sd version wrote it. Run `sd abort` to back it up and clear it, or finish the merge with that version")
            } else {
                error
            }
        })?;
    if !existed {
        return Ok(None);
    }
    if !matches!(
        transaction.version,
        MERGE_TRANSACTION_VERSION | MERGE_TRANSACTION_RESOLUTION_VERSION
    ) {
        return Err(format!(
            "unsupported merge transaction version {} at {} (expected {} or {})",
            transaction.version,
            path.display(),
            MERGE_TRANSACTION_VERSION,
            MERGE_TRANSACTION_RESOLUTION_VERSION
        ));
    }
    if transaction.id.trim().is_empty()
        || !matches!(
            transaction.origin.as_str(),
            "stream-merge" | "sidequest-refresh" | "sidequest-rebase" | "remote-pull"
        )
        || (transaction.origin == "sidequest-rebase") != transaction.replay.is_some()
        || transaction.mine_commit.trim().is_empty()
        || transaction.other_commit.trim().is_empty()
        || transaction.base.trim().is_empty()
        || transaction.partial_tree.trim().is_empty()
        || transaction.target_ref.trim().is_empty()
        || transaction.created_at.trim().is_empty()
    {
        return Err(format!(
            "merge transaction {} is incomplete",
            path.display()
        ));
    }
    Uuid::parse_str(&transaction.id)
        .map_err(|error| format!("invalid merge transaction id: {error}"))?;
    let _ = parse_merge_oid(&transaction.mine_commit, "merge commit of mine")?;
    let _ = parse_merge_oid(&transaction.other_commit, "merge commit of other")?;
    let _ = parse_merge_oid(&transaction.base, "merge base")?;
    let _ = parse_merge_oid(&transaction.partial_tree, "merge partial tree")?;
    if !valid_merge_transaction_target(&transaction)
        || transaction
            .source_stream
            .as_deref()
            .is_some_and(|source| source.trim().is_empty())
        || !valid_unique_paths(&transaction.conflict_paths)
        || !valid_unique_paths(&transaction.touched_paths)
        || !valid_unique_paths(&transaction.resolution_paths)
        || (!transaction.resolution_paths.is_empty()
            && transaction.version != MERGE_TRANSACTION_RESOLUTION_VERSION)
        || transaction.resolution_paths.iter().any(|path| {
            !transaction.touched_paths.contains(path) || transaction.conflict_paths.contains(path)
        })
    {
        return Err(format!(
            "merge transaction {} has invalid recovery metadata",
            path.display()
        ));
    }
    Ok(Some(transaction))
}

pub(crate) fn validate_merge_transaction_graph(
    repository: &GitRepository,
    transaction: &MergeTransaction,
) -> Result<(), String> {
    let current = parse_merge_oid(&transaction.mine_commit, "merge commit of mine")?;
    let other = parse_merge_oid(&transaction.other_commit, "merge commit of other")?;
    let base = parse_merge_oid(&transaction.base, "merge base")?;
    let _partial_tree = parse_merge_oid(&transaction.partial_tree, "merge partial tree")?;
    if let Some(replay) = &transaction.replay {
        let original_base = parse_merge_oid(&replay.original_base, "original sidequest base")?;
        let onto = parse_merge_oid(&replay.onto, "pinned origin")?;
        let tip = parse_merge_oid(&replay.tip, "replay progress")?;
        if replay.entry_id.is_empty()
            || transaction.sidequest_name.is_none()
            || transaction.source_stream.is_some()
            || !repository
                .is_ancestor(original_base, current)
                .map_err(|e| e.to_string())?
            || !repository
                .is_ancestor(original_base, onto)
                .map_err(|e| e.to_string())?
            || !repository
                .is_ancestor(onto, tip)
                .map_err(|e| e.to_string())?
        {
            return Err("invalid sidequest replay checkpoint".to_owned());
        }
        return Ok(());
    }
    let actual_base = repository
        .merge_base(current, other)
        .map_err(|error| error.to_string())?;
    if actual_base != base {
        return Err("merge transaction base no longer matches its two input commits".to_owned());
    }
    if let Some(source) = transaction.source_stream.as_deref() {
        let source_ref = if source.starts_with("refs/") {
            source.to_owned()
        } else {
            format!("{STREAM_REF_PREFIX}{source}")
        };
        let reference = repository
            .resolve_reference(&source_ref)
            .map_err(|error| error.to_string())?;
        let source_target = reference.target.ok_or_else(|| {
            format!("stream {source} reference does not point directly to a commit")
        })?;
        if source_target != other {
            return Err(format!(
                "merge source stream {source} changed while the merge was in progress"
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_merge_conflict_store(
    transaction: &MergeTransaction,
    store: &CarriedConflictStore,
) -> Result<(), String> {
    let expected = transaction.conflict_paths.iter().collect::<BTreeSet<_>>();
    let mut unique = BTreeSet::new();
    for path in store.conflicts.iter().map(|conflict| &conflict.path) {
        if !expected.contains(path) || !unique.insert(path) {
            return Err(
                "merge conflict sidecar contains paths not recorded by its transaction".to_owned(),
            );
        }
    }
    if transaction.conflict_paths.is_empty() && !store.conflicts.is_empty() {
        return Err(
            "merge transaction has no conflicts but its conflict sidecar is not empty".to_owned(),
        );
    }
    Ok(())
}

pub(crate) fn validate_merge_restart_transaction(
    repository: &GitRepository,
    workspace_root: &Path,
    worktree: &str,
) -> Result<(), String> {
    let paths = WorkspacePaths::new(workspace_root);
    let transaction_path = paths.merge_transaction_path(worktree);
    let transaction = read_merge_transaction(&transaction_path)?.ok_or_else(|| {
        format!(
            "merge recovery marker {} disappeared during startup",
            transaction_path.display()
        )
    })?;
    let conflict_path = paths.conflicts_path(worktree);
    let (store, existed) =
        conflicts::read_conflict_store(&conflict_path).map_err(|error| error.to_string())?;
    if let Some(replay) = &transaction.replay {
        if replay.phase != ReplayPhase::Resolving {
            return validate_merge_transaction_graph(repository, &transaction);
        }
    }
    if !existed {
        return Err(format!(
            "merge transaction {} exists but its conflict sidecar is missing",
            transaction_path.display()
        ));
    }
    validate_merge_transaction_graph(repository, &transaction)?;
    validate_merge_conflict_store(&transaction, &store)
}

fn valid_unique_paths(paths: &[String]) -> bool {
    let mut unique = BTreeSet::new();
    paths
        .iter()
        .all(|path| valid_relative_path(path) && unique.insert(path))
}

fn valid_merge_transaction_target(transaction: &MergeTransaction) -> bool {
    let target = transaction.target_ref.as_str();
    let stream_target = target
        .strip_prefix(STREAM_REF_PREFIX)
        .is_some_and(|name| !name.is_empty());
    let remote_branch = transaction.origin == "remote-pull"
        && target
            .strip_prefix("refs/heads/")
            .is_some_and(|name| !name.is_empty());
    stream_target || remote_branch
}

fn parse_merge_oid(value: &str, label: &str) -> Result<Oid, String> {
    Oid::from_str(value).map_err(|error| format!("invalid {label} {value}: {error}"))
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExpectedPath {
    pub(crate) path: String,
    pub(crate) action: String,
    #[serde(rename = "oldBlob")]
    pub(crate) old_blob: Option<String>,
    #[serde(rename = "parentBlob")]
    pub(crate) parent_blob: Option<String>,
    #[serde(rename = "type")]
    pub(crate) file_type: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TransactionPhase {
    Prepared,
    RefMoved,
    IndexRestored,
    PendingRecorded,
    StateUpdated,
    Complete,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UnsubmitMode {
    #[default]
    Single,
    Range,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnsubmitTransaction {
    pub(crate) version: u32,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mode: Option<UnsubmitMode>,
    #[serde(rename = "operationId")]
    pub(crate) operation_id: String,
    #[serde(rename = "targetRef")]
    pub(crate) target_ref: String,
    pub(crate) stream: Option<String>,
    #[serde(rename = "oldTip")]
    pub(crate) old_tip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) base: Option<String>,
    pub(crate) expected: Vec<ExpectedPath>,
    #[serde(default)]
    pub(crate) changelist: Option<String>,
    #[serde(
        rename = "removedCommits",
        alias = "removed_commits",
        default,
        skip_serializing_if = "is_zero"
    )]
    pub(crate) removed_commits: usize,
    #[serde(rename = "recoveryRef")]
    pub(crate) recovery_ref: String,
    pub(crate) phase: TransactionPhase,
    #[serde(rename = "createdAt")]
    pub(crate) created_at: String,
    #[serde(rename = "updatedAt")]
    pub(crate) updated_at: String,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum UnsubmitTransactionState {
    Missing,
    Active,
    Complete,
}

pub(crate) fn validate_unsubmit_restart_transaction(
    repository: &GitRepository,
    path: &Path,
) -> Result<UnsubmitTransactionState, String> {
    match inspect_unsubmit_transaction(path)? {
        UnsubmitTransactionState::Missing => {
            return Err(format!(
                "unsubmit recovery marker {} disappeared during startup",
                path.display()
            ));
        }
        UnsubmitTransactionState::Complete => return Ok(UnsubmitTransactionState::Complete),
        UnsubmitTransactionState::Active => {}
    }
    let transaction = read_unsubmit_transaction(path)?.ok_or_else(|| {
        format!(
            "unsubmit recovery marker {} disappeared during startup",
            path.display()
        )
    })?;
    let old_tip = parse_unsubmit_oid(&transaction.old_tip, "old tip")?;
    let base = parse_unsubmit_oid(unsubmit_base_ref(&transaction)?, "base")?;
    validate_unsubmit_transaction(repository, &transaction, old_tip, base)?;
    Ok(UnsubmitTransactionState::Active)
}

pub(crate) fn inspect_unsubmit_transaction(
    path: &Path,
) -> Result<UnsubmitTransactionState, String> {
    let Some(transaction) = read_unsubmit_transaction(path)? else {
        return Ok(UnsubmitTransactionState::Missing);
    };
    validate_unsubmit_transaction_shape(&transaction)?;
    if transaction.phase == TransactionPhase::Complete {
        Ok(UnsubmitTransactionState::Complete)
    } else {
        Ok(UnsubmitTransactionState::Active)
    }
}

pub(crate) fn read_unsubmit_transaction(
    path: &Path,
) -> Result<Option<UnsubmitTransaction>, String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "could not read unsubmit transaction {}: {error}",
                path.display()
            ));
        }
    };
    let value: Value = serde_json::from_str(&contents).map_err(|error| {
        format!(
            "could not parse unsubmit transaction {}: {error}",
            path.display()
        )
    })?;
    let version = value
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            format!(
                "unsubmit transaction {} has no numeric version",
                path.display()
            )
        })?;
    let mode = value.get("mode").and_then(Value::as_str);
    let supported = matches!(
        (version, mode),
        (1, None | Some("single")) | (2, Some("range"))
    );
    if !supported {
        return Err(format!(
            "unsupported unsubmit transaction version {version} at {}",
            path.display()
        ));
    }
    let mut transaction = serde_json::from_value(value).map_err(|error| {
        format!(
            "could not validate unsubmit transaction {}: {error}",
            path.display()
        )
    })?;
    normalize_unsubmit_transaction(&mut transaction);
    validate_unsubmit_transaction_shape(&transaction).map_err(|error| {
        format!(
            "could not validate unsubmit transaction {}: {error}",
            path.display()
        )
    })?;
    Ok(Some(transaction))
}

pub(crate) fn unsubmit_transaction_mode(transaction: &UnsubmitTransaction) -> UnsubmitMode {
    transaction.mode.unwrap_or_default()
}

pub(crate) fn unsubmit_base_ref(transaction: &UnsubmitTransaction) -> Result<&str, String> {
    match transaction.version {
        UNSUBMIT_TRANSACTION_VERSION => transaction
            .parent
            .as_deref()
            .ok_or_else(|| "unsubmit transaction is missing parent".to_owned()),
        UNSUBMIT_RANGE_TRANSACTION_VERSION => transaction
            .base
            .as_deref()
            .ok_or_else(|| "unsubmit transaction is missing base".to_owned()),
        version => Err(format!(
            "unsupported unsubmit transaction version {version}"
        )),
    }
}

pub(crate) fn parse_unsubmit_oid(value: &str, label: &str) -> Result<Oid, String> {
    Oid::from_str(value).map_err(|error| format!("invalid transaction {label}: {error}"))
}

pub(crate) fn validate_unsubmit_transaction(
    repository: &GitRepository,
    transaction: &UnsubmitTransaction,
    old_tip: Oid,
    parent: Oid,
) -> Result<(), String> {
    validate_unsubmit_transaction_shape(transaction)?;
    let named = transaction.stream.is_some();
    if named && !repository.info().detached {
        return Err(
            "unsubmit transaction belongs to a named stream, but HEAD is on a branch".to_owned(),
        );
    }
    if !named && repository.info().detached {
        return Err(
            "cannot resume unsubmit on detached HEAD outside a named Soda stream".to_owned(),
        );
    }
    if repository.info().state != crate::git_engine::RepositoryState::Clean {
        return Err(
            "a repository operation is in progress; unsubmit recovery is blocked".to_owned(),
        );
    }
    if !named {
        let target_ref = repository
            .info()
            .head_name
            .clone()
            .ok_or_else(|| "cannot identify the active branch ref".to_owned())?;
        if target_ref != transaction.target_ref {
            return Err(format!(
                "unsubmit transaction targets {}, but HEAD is on {target_ref}",
                transaction.target_ref
            ));
        }
    }
    // WHY: A named stream moves its reference before its detached HEAD, so an interruption can
    // leave them on different commits. A branch reference moves HEAD with it.
    let between_writes = named && transaction.phase == TransactionPhase::Prepared;
    let head = repository
        .head_commit()
        .map_err(|error| error.to_string())?;
    let active_target = repository
        .resolve_reference(&transaction.target_ref)
        .map_err(|error| error.to_string())?
        .target;
    if !matches!(active_target, Some(target) if target == old_tip || target == parent)
        || !matches!(head, current if current == old_tip || current == parent)
        || (active_target != Some(head) && !between_writes)
    {
        return Err(format!(
            "unsubmit transaction target {} drifted from {} or {}",
            transaction.target_ref, old_tip, parent
        ));
    }
    let recovery_target = repository
        .resolve_reference(&transaction.recovery_ref)
        .map_err(|error| error.to_string())?
        .target;
    if recovery_target != Some(old_tip) {
        return Err(format!(
            "unsubmit recovery ref {} does not point at {}",
            transaction.recovery_ref, old_tip
        ));
    }
    match unsubmit_transaction_mode(transaction) {
        UnsubmitMode::Single => {
            let parents = repository
                .commit_parents(old_tip)
                .map_err(|error| error.to_string())?;
            if parents != [parent] {
                return Err(format!(
                    "unsubmit transaction parent does not match the single parent of {old_tip}"
                ));
            }
        }
        UnsubmitMode::Range => {
            if transaction.version != UNSUBMIT_RANGE_TRANSACTION_VERSION
                || transaction.removed_commits == 0
                || parent == old_tip
            {
                return Err("invalid range unsubmit transaction metadata".to_owned());
            }
            let commits = repository
                .commit_range(parent, old_tip)
                .map_err(|error| error.to_string())?;
            if commits.len() != transaction.removed_commits {
                return Err(
                    "unsubmit transaction commit range does not match repository history"
                        .to_owned(),
                );
            }
            for commit in commits {
                if let Some(remote) = repository
                    .remote_branches_containing(commit)
                    .map_err(|error| error.to_string())?
                    .first()
                {
                    return Err(format!(
                        "cannot resume unsubmit {old_tip}; commit {commit} is published or reachable from {remote}"
                    ));
                }
            }
        }
    }
    let expected_changelist = match unsubmit_transaction_mode(transaction) {
        UnsubmitMode::Single => Some(format!("unsubmit-{}", transaction.operation_id)),
        UnsubmitMode::Range => (!transaction.expected.is_empty())
            .then(|| format!("unsubmit-{}", transaction.operation_id)),
    };
    if transaction.recovery_ref
        != format!("{UNSUBMIT_RECOVERY_REF_PREFIX}{}", transaction.operation_id)
        || transaction.changelist != expected_changelist
    {
        return Err("unsubmit transaction metadata does not match its operation id".to_owned());
    }
    let expected = derive_unsubmit_expected_paths(repository, parent, old_tip)?;
    if expected != transaction.expected {
        return Err(
            "unsubmit transaction path expectations do not match repository history".to_owned(),
        );
    }
    let published = repository
        .remote_branches_containing(old_tip)
        .map_err(|error| error.to_string())?;
    if let Some(remote) = published.first() {
        return Err(format!(
            "cannot resume unsubmit {old_tip}; it is published or reachable from {remote}"
        ));
    }
    Ok(())
}

pub(crate) fn validate_unsubmit_transaction_shape(
    transaction: &UnsubmitTransaction,
) -> Result<(), String> {
    if transaction.operation_id.trim().is_empty()
        || transaction.target_ref.trim().is_empty()
        || !match transaction.stream.as_deref() {
            Some(name) => {
                !name.is_empty() && transaction.target_ref == format!("{STREAM_REF_PREFIX}{name}")
            }
            None => transaction.target_ref.starts_with("refs/heads/"),
        }
        || transaction.recovery_ref.trim().is_empty()
        || !transaction
            .recovery_ref
            .starts_with(UNSUBMIT_RECOVERY_REF_PREFIX)
        || transaction.created_at.trim().is_empty()
        || transaction.updated_at.trim().is_empty()
        || transaction
            .expected
            .iter()
            .map(|entry| entry.path.as_str())
            .any(|path| !valid_relative_path(path))
    {
        return Err("unsubmit transaction has invalid recovery metadata".to_owned());
    }
    let mut expected_paths = BTreeSet::new();
    for entry in &transaction.expected {
        if !matches!(entry.action.as_str(), "add" | "edit" | "delete")
            || !expected_paths.insert(&entry.path)
            || entry.file_type.trim().is_empty()
        {
            return Err("unsubmit transaction has invalid expected path metadata".to_owned());
        }
        for blob in [entry.old_blob.as_deref(), entry.parent_blob.as_deref()]
            .into_iter()
            .flatten()
        {
            Oid::from_str(blob).map_err(|error| {
                format!(
                    "unsubmit transaction has an invalid blob for {}: {error}",
                    entry.path
                )
            })?;
        }
    }
    Oid::from_str(&transaction.old_tip)
        .map_err(|error| format!("unsubmit transaction has an invalid old tip: {error}"))?;
    for oid in [transaction.parent.as_deref(), transaction.base.as_deref()]
        .into_iter()
        .flatten()
    {
        Oid::from_str(oid).map_err(|error| {
            format!("unsubmit transaction has an invalid base or parent: {error}")
        })?;
    }
    let valid = match transaction.version {
        UNSUBMIT_TRANSACTION_VERSION => {
            transaction.parent.is_some()
                && transaction.base.is_none()
                && matches!(transaction.removed_commits, 0 | 1)
                && transaction
                    .mode
                    .is_none_or(|mode| mode == UnsubmitMode::Single)
        }
        UNSUBMIT_RANGE_TRANSACTION_VERSION => {
            transaction.mode == Some(UnsubmitMode::Range)
                && ((transaction.base.is_some() && transaction.parent.is_none())
                    || (transaction.base.is_none() && transaction.parent.is_some()))
                && transaction.removed_commits > 0
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err("invalid unsubmit transaction version and field combination".to_owned())
    }
}

pub(crate) fn derive_unsubmit_expected_paths(
    repository: &GitRepository,
    parent: Oid,
    old_tip: Oid,
) -> Result<Vec<ExpectedPath>, String> {
    repository
        .diff_commits(parent, old_tip)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|entry| {
            let (path, action) = match entry.status {
                Delta::Added => (
                    entry
                        .new_path
                        .ok_or_else(|| "added diff is missing its path".to_owned())?,
                    "add",
                ),
                Delta::Deleted => (
                    entry
                        .old_path
                        .ok_or_else(|| "deleted diff is missing its path".to_owned())?,
                    "delete",
                ),
                Delta::Modified | Delta::Typechange => (
                    entry
                        .new_path
                        .or(entry.old_path)
                        .ok_or_else(|| "modified diff is missing its path".to_owned())?,
                    "edit",
                ),
                status => {
                    return Err(format!("unsupported unsubmit diff status {status:?}"));
                }
            };
            let old_blob = repository
                .lookup_blob_at(old_tip, Path::new(&path))
                .map_err(|error| error.to_string())?
                .map(|oid| oid.to_string());
            let parent_blob = repository
                .lookup_blob_at(parent, Path::new(&path))
                .map_err(|error| error.to_string())?
                .map(|oid| oid.to_string());
            let valid = match action {
                "add" => old_blob.is_some() && parent_blob.is_none(),
                "delete" => old_blob.is_none() && parent_blob.is_some(),
                _ => old_blob.is_some() && parent_blob.is_some(),
            };
            if !valid {
                return Err(format!("inconsistent {action} tree delta for {path}"));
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

fn normalize_unsubmit_transaction(transaction: &mut UnsubmitTransaction) {
    match transaction.version {
        UNSUBMIT_TRANSACTION_VERSION => {
            transaction.mode = None;
            transaction.removed_commits = 0;
        }
        UNSUBMIT_RANGE_TRANSACTION_VERSION
            if transaction.base.is_none() && transaction.parent.is_some() =>
        {
            transaction.base = transaction.parent.take();
        }
        _ => {}
    }
}

pub(crate) fn valid_relative_path(path: &str) -> bool {
    let candidate = Path::new(path);
    !path.trim().is_empty()
        && !candidate.is_absolute()
        && !candidate.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}
