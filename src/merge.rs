use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::conflicts::{self, CarriedConflict, SideRef};
use crate::git_engine::{GitMergeConflict, GitMergeResult, GitRepository, GitSignature};
use crate::locks::{self, GuardedError};
use crate::resolution_cache::{self, ResolutionCacheEntry};
use crate::sidecar;
use crate::stream::{self, DEFAULT_STREAM};
use crate::workspace::DEFAULT_CHANGELIST;
use crate::workspace_init::WorkspaceContext;
use crate::workspace_paths::WorkspacePaths;

const MERGE_TRANSACTION_VERSION: u32 = 2;
const MERGE_TRANSACTION_RESOLUTION_VERSION: u32 = 3;
const STREAM_REF_PREFIX: &str = "refs/sd/streams/";
const STREAMS_SCHEMA_VERSION: u32 = 4;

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

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MergeTransaction {
    pub version: u32,
    pub id: String,
    pub origin: String,
    #[serde(rename = "currentCommit")]
    pub current_commit: String,
    #[serde(rename = "incomingCommit")]
    pub incoming_commit: String,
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
}

impl MergeTransaction {
    fn accepted_paths(&self) -> Vec<String> {
        self.conflict_paths
            .iter()
            .chain(&self.resolution_paths)
            .cloned()
            .collect()
    }
}

#[derive(Clone, Debug, Deserialize)]
struct StreamsState {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    streams: BTreeMap<String, StreamEntry>,
    current: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
struct StreamEntry {
    #[serde(default)]
    name: String,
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

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, MergeError> {
    crate::snapshot::assert_native_ownership_before_context(requested_root)
        .map_err(MergeError::Failed)?;
    let mode = parse_mode(args)?;
    let timestamp = timestamp_now()?;
    let context = crate::workspace_init::cli_workspace_for_transaction_recovery(
        requested_root,
        timestamp.clone(),
    )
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
        MergeMode::Continue => run_locked(&context, || continue_merge_locked(&context, None)),
        MergeMode::Abort => run_locked(&context, || abort_merge_locked(&context, None)),
    }
}

pub fn run_continue_guarded(
    requested_root: &Path,
    expected_transaction_id: &str,
) -> Result<Value, MergeError> {
    let (context, _) = guarded_merge_context(requested_root)?;
    run_locked(&context, || {
        continue_merge_locked(&context, Some(expected_transaction_id))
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
        match crate::unsubmit::validate_restart_transaction(&context.repository, &unsubmit_path)
            .map_err(|error| MergeError::Failed(error.to_string()))?
        {
            crate::unsubmit::UnsubmitTransactionState::Active => {
                return Err(MergeError::Failed(
                    "an unsubmit transaction is in progress; resume it before recording ancestry"
                        .to_owned(),
                ));
            }
            crate::unsubmit::UnsubmitTransactionState::Complete
            | crate::unsubmit::UnsubmitTransactionState::Missing => {}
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
    if !context
        .repository
        .worktree_status()
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .is_empty()
    {
        return Err(MergeError::Failed(
            "dirty worktree blocks merge ancestry".to_owned(),
        ));
    }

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
    let incoming = crate::remote_sync::fetch_branch(&context.repository, remote, branch)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .ok_or_else(|| MergeError::Failed(format!("remote branch {source} does not exist")))?;
    let tree = context
        .repository
        .commit_tree_id(current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let already_integrated = context
        .repository
        .is_ancestor(incoming, current)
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
        "current": current.to_string(),
        "incoming": incoming.to_string(),
        "tree": tree.to_string(),
        "parents": [current.to_string(), incoming.to_string()],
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
            &[current, incoming],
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
            parse_oid(&transaction.current_commit, "merge current commit")?,
            parse_oid(&transaction.incoming_commit, "merge incoming commit")?,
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
        // Older executables must reject, not silently omit, dependent resolutions.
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
    run_locked(context, || continue_merge_locked(context, None))
}

pub struct SidequestRefreshInput<'a> {
    pub sidequest_path: &'a Path,
    pub name: &'a str,
    pub stream_ref: &'a str,
    pub current: Oid,
    pub incoming: Oid,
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
        incoming,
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
                    name: current.to_string(),
                    kind: "commit".to_owned(),
                    location: "local".to_owned(),
                    current: true,
                    commit: current.to_string(),
                    extra: BTreeMap::new(),
                },
                SideRef {
                    r#ref: incoming.to_string(),
                    name: incoming.to_string(),
                    kind: "commit".to_owned(),
                    location: "local".to_owned(),
                    current: false,
                    commit: incoming.to_string(),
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
        version: MERGE_TRANSACTION_VERSION,
        id: Uuid::new_v4().to_string(),
        origin: "sidequest-refresh".to_owned(),
        current_commit: current.to_string(),
        incoming_commit: incoming.to_string(),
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
    };
    sidecar::write_json_atomic(&transaction_path, &transaction)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    for conflict in conflict_list {
        materialize_write(
            &context.repo_root,
            &conflict.path,
            Some(&conflict.marker_bytes),
            conflict.ours.mode.or(conflict.theirs.mode),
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
    let paths = WorkspacePaths::new(workspace_root);
    let transaction_path = paths.merge_transaction_path(worktree);
    let transaction = read_transaction(&transaction_path)?.ok_or_else(|| {
        MergeError::Failed(format!(
            "merge recovery marker {} disappeared during startup",
            transaction_path.display()
        ))
    })?;
    let conflict_path = paths.conflicts_path(worktree);
    let (store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(format!(
            "merge transaction {} exists but its conflict sidecar is missing",
            transaction_path.display()
        )));
    }
    validate_transaction_graph(repository, &transaction)?;
    validate_conflict_store(&transaction, &store)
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

fn start_locked(
    context: &WorkspaceContext,
    source: &str,
    force: bool,
) -> Result<Value, MergeError> {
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
        match crate::unsubmit::validate_restart_transaction(&context.repository, &unsubmit_path)
            .map_err(|error| MergeError::Failed(error.to_string()))?
        {
            crate::unsubmit::UnsubmitTransactionState::Active => {
                return Err(MergeError::Failed(
                    "an unsubmit transaction is in progress; resume it before starting a merge"
                        .to_owned(),
                ));
            }
            crate::unsubmit::UnsubmitTransactionState::Complete
            | crate::unsubmit::UnsubmitTransactionState::Missing => {}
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
        let status = context
            .repository
            .worktree_status()
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        if !status.is_empty() {
            return Err(MergeError::Failed(
                "dirty worktree blocks named stream merge".to_owned(),
            ));
        }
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

    let current_ref = format!("{STREAM_REF_PREFIX}{current}");
    let source_ref = format!("{STREAM_REF_PREFIX}{source}");
    let current_target = direct_reference_target(&context.repository, &current_ref, current)?;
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
        current_commit: current_target.to_string(),
        incoming_commit: source_target.to_string(),
        base: base.to_string(),
        partial_tree: result.partial_tree.to_string(),
        conflict_paths: result
            .conflicts
            .iter()
            .map(|conflict| conflict.path.clone())
            .collect(),
        resolution_paths: Vec::new(),
        target_ref: current_ref,
        source_stream: Some(source.to_owned()),
        touched_paths: result.touched_paths.clone(),
        created_at: timestamp.clone(),
        sidequest_name: None,
    };

    let cache = resolution_cache::read_workspace_resolution_cache(&paths)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let mut conflict_records = Vec::new();
    for conflict in &result.conflicts {
        let triple_hash = resolution_cache::triple_hash(
            conflict.base.bytes.as_deref(),
            conflict.ours.bytes.as_deref(),
            conflict.theirs.bytes.as_deref(),
            conflict.base.mode,
            conflict.ours.mode,
            conflict.theirs.mode,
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
                    current: true,
                    commit: current_target.to_string(),
                    extra: BTreeMap::new(),
                },
                SideRef {
                    r#ref: source.to_owned(),
                    name: source.to_owned(),
                    kind: "stream".to_owned(),
                    location: "local".to_owned(),
                    current: false,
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
            conflict.ours.mode.or(conflict.theirs.mode),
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
            &transaction.current_commit,
            &transaction.incoming_commit,
            unresolved_count,
            result
                .conflicts
                .iter()
                .filter(|conflict| unresolved_paths.contains(conflict.path.as_str()))
                .map(|conflict| &conflict.path),
        ))
    }
}

fn continue_merge_locked(
    context: &WorkspaceContext,
    expected_transaction_id: Option<&str>,
) -> Result<Value, MergeError> {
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
        .list_index_entries()
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| (1..=3).contains(&entry.stage))
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if !staged.is_empty() {
        return Err(MergeError::Failed(format!(
            "cannot continue; unresolved index stages remain in {}",
            staged.join(", ")
        )));
    }
    for path in &transaction.accepted_paths() {
        validate_resolution_mode(&context.repository, path)?;
        let bytes = context
            .repository
            .read_worktree_bytes(Path::new(path))
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        match bytes {
            Some(bytes) => {
                if conflicts::contains_conflict_marker(&bytes) {
                    return Err(MergeError::Failed(format!(
                        "cannot continue; conflict markers remain in {path}"
                    )));
                }
            }
            None if staged
                .iter()
                .any(|staged_path| staged_path.as_str() == path.as_str()) =>
            {
                return Err(MergeError::Failed(format!(
                    "cannot continue; unresolved index stages remain for missing path {path}"
                )));
            }
            None => {}
        }
    }

    context
        .repository
        .require_commit_allowed()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let tree = context.repository.with_index_transaction(|| {
        let staged = context
            .repository
            .list_index_entries()?
            .into_iter()
            .filter(|entry| (1..=3).contains(&entry.stage))
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        if !staged.is_empty() {
            return Err(MergeError::Failed(format!(
                "cannot continue; unresolved index stages remain in {}",
                staged.join(", ")
            )));
        }
        context.repository.advance_unchanged_index_paths(
            context.repository.commit_tree_id(parse_oid(
                &transaction.current_commit,
                "current merge commit",
            )?)?,
            parse_oid(&transaction.partial_tree, "merge partial tree")?,
            &transaction.accepted_paths(),
        )?;
        replay_clean_transaction(context, &transaction)?;
        stage_resolved_transaction(context, &transaction)?;
        context
            .repository
            .write_tree_with_index_paths(
                parse_oid(&transaction.partial_tree, "merge partial tree")?,
                &transaction.accepted_paths(),
            )
            .map_err(MergeError::from)
    })?;

    let current = parse_oid(&transaction.current_commit, "current merge commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "incoming merge commit")?;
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
        crate::sidequest_fold::current_signature(&home, workspace_root, &context.repo_root)
            .map_err(|error| MergeError::Failed(error.to_string()))?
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
        .commit_object(tree, &[current, incoming], &message, &signature, &signature)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    context
        .repository
        .update_reference_cas(&transaction.target_ref, commit, Some(current))
        .map_err(|error| MergeError::Failed(error.to_string()))?;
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
            crate::sidequest_fold::complete_refresh_after_merge(
                &home,
                name,
                &transaction.incoming_commit,
            )
            .map_err(|error| MergeError::Failed(error.to_string()))?;
        }
    }
    clear_state(&paths, &context.worktree, &transaction_path)?;
    Ok(json!([{
        "status": "completed",
        "commit": commit.to_string(),
        "parents": [current.to_string(), incoming.to_string()],
        "stream": transaction.target_ref.trim_start_matches(STREAM_REF_PREFIX),
    }]))
}

fn abort_merge_locked(
    context: &WorkspaceContext,
    expected_transaction_id: Option<&str>,
) -> Result<Value, MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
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
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "merge transaction exists but its conflict sidecar is missing".to_owned(),
        ));
    }
    validate_transaction_state(&context.repository, &transaction, &store)?;

    let current = parse_oid(&transaction.current_commit, "current merge commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "incoming merge commit")?;
    let base = parse_oid(&transaction.base, "merge base")?;
    let touched = if transaction.touched_paths.is_empty() {
        union_changed_paths(&context.repository, base, current, incoming)?
    } else {
        transaction.touched_paths.clone()
    };
    for path in &touched {
        restore_path(&context.repo_root, &context.repository, current, path)?;
    }
    let current_tree = context
        .repository
        .commit_tree_id(current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    context
        .repository
        .read_tree(current_tree)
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
    let fallback = MergeTransaction {
        version: MERGE_TRANSACTION_VERSION,
        id: String::new(),
        origin: String::new(),
        current_commit: String::new(),
        incoming_commit: String::new(),
        base: String::new(),
        partial_tree: String::new(),
        conflict_paths: Vec::new(),
        resolution_paths: Vec::new(),
        target_ref: String::new(),
        source_stream: None,
        touched_paths: Vec::new(),
        created_at: String::new(),
        sidequest_name: None,
    };
    let (transaction, existed) = sidecar::read_json_strict(path, fallback)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Ok(None);
    }
    if !matches!(
        transaction.version,
        MERGE_TRANSACTION_VERSION | MERGE_TRANSACTION_RESOLUTION_VERSION
    ) {
        return Err(MergeError::Failed(format!(
            "unsupported merge transaction version {} at {} (expected {} or {})",
            transaction.version,
            path.display(),
            MERGE_TRANSACTION_VERSION,
            MERGE_TRANSACTION_RESOLUTION_VERSION
        )));
    }
    if transaction.id.trim().is_empty()
        || !matches!(
            transaction.origin.as_str(),
            "stream-merge" | "sidequest-refresh" | "remote-pull"
        )
        || transaction.current_commit.trim().is_empty()
        || transaction.incoming_commit.trim().is_empty()
        || transaction.base.trim().is_empty()
        || transaction.partial_tree.trim().is_empty()
        || transaction.target_ref.trim().is_empty()
        || transaction.created_at.trim().is_empty()
    {
        return Err(MergeError::Failed(format!(
            "merge transaction {} is incomplete",
            path.display()
        )));
    }
    Uuid::parse_str(&transaction.id)
        .map_err(|error| MergeError::Failed(format!("invalid merge transaction id: {error}")))?;
    let _ = parse_oid(&transaction.current_commit, "merge current commit")?;
    let _ = parse_oid(&transaction.incoming_commit, "merge incoming commit")?;
    let _ = parse_oid(&transaction.base, "merge base")?;
    let _ = parse_oid(&transaction.partial_tree, "merge partial tree")?;
    if !valid_transaction_target(&transaction)
        || transaction
            .source_stream
            .as_deref()
            .is_some_and(|source| source.trim().is_empty())
        || !valid_paths(&transaction.conflict_paths)
        || !valid_paths(&transaction.touched_paths)
        || !valid_paths(&transaction.resolution_paths)
        || (!transaction.resolution_paths.is_empty()
            && transaction.version != MERGE_TRANSACTION_RESOLUTION_VERSION)
        || transaction.resolution_paths.iter().any(|path| {
            !transaction.touched_paths.contains(path) || transaction.conflict_paths.contains(path)
        })
    {
        return Err(MergeError::Failed(format!(
            "merge transaction {} has invalid recovery metadata",
            path.display()
        )));
    }
    Ok(Some(transaction))
}

fn valid_paths(paths: &[String]) -> bool {
    let mut unique = BTreeSet::new();
    paths.iter().all(|path| {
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
            && unique.insert(path)
    })
}

fn valid_transaction_target(transaction: &MergeTransaction) -> bool {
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

fn validate_transaction_graph(
    repository: &GitRepository,
    transaction: &MergeTransaction,
) -> Result<(), MergeError> {
    let current = parse_oid(&transaction.current_commit, "merge current commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "merge incoming commit")?;
    let base = parse_oid(&transaction.base, "merge base")?;
    let _partial_tree = parse_oid(&transaction.partial_tree, "merge partial tree")?;
    let actual_base = repository
        .merge_base(current, incoming)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if actual_base != base {
        return Err(MergeError::Failed(
            "merge transaction base no longer matches its two input commits".to_owned(),
        ));
    }
    if let Some(source) = transaction.source_stream.as_deref() {
        let source_ref = if source.starts_with("refs/") {
            source.to_owned()
        } else {
            format!("{STREAM_REF_PREFIX}{source}")
        };
        let source_target = direct_reference_target(repository, &source_ref, source)?;
        if source_target != incoming {
            return Err(MergeError::Failed(format!(
                "merge source stream {source} changed while the merge was in progress"
            )));
        }
    }
    Ok(())
}

fn validate_conflict_store(
    transaction: &MergeTransaction,
    store: &conflicts::CarriedConflictStore,
) -> Result<(), MergeError> {
    let expected = transaction.conflict_paths.iter().collect::<BTreeSet<_>>();
    let mut unique = BTreeSet::new();
    for path in store.conflicts.iter().map(|conflict| &conflict.path) {
        if !expected.contains(path) || !unique.insert(path) {
            return Err(MergeError::Failed(
                "merge conflict sidecar contains paths not recorded by its transaction".to_owned(),
            ));
        }
    }
    if transaction.conflict_paths.is_empty() && !store.conflicts.is_empty() {
        return Err(MergeError::Failed(
            "merge transaction has no conflicts but its conflict sidecar is not empty".to_owned(),
        ));
    }
    Ok(())
}

fn validate_transaction_state(
    repository: &GitRepository,
    transaction: &MergeTransaction,
    store: &conflicts::CarriedConflictStore,
) -> Result<(), MergeError> {
    validate_transaction_graph(repository, transaction)?;
    let current = parse_oid(&transaction.current_commit, "merge current commit")?;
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
    let current = parse_oid(&transaction.current_commit, "merge current commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "merge incoming commit")?;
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
    if parents.as_slice() != [current, incoming] {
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
        "parents": [current.to_string(), incoming.to_string()],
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
    let current = parse_oid(&transaction.current_commit, "merge current commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "merge incoming commit")?;
    let base = parse_oid(&transaction.base, "merge base")?;
    let expected_partial = parse_oid(&transaction.partial_tree, "merge partial tree")?;
    let result: GitMergeResult = context
        .repository
        .merge_commits(base, current, incoming)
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

fn read_streams(paths: &WorkspacePaths) -> Result<StreamsState, MergeError> {
    let fallback = StreamsState {
        schema_version: STREAMS_SCHEMA_VERSION,
        streams: BTreeMap::new(),
        current: BTreeMap::new(),
    };
    let (state, existed) = sidecar::read_json_strict(&paths.streams_path(), fallback)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "named stream state is missing; run 'sd stream' first".to_owned(),
        ));
    }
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
    let ours_mode = conflicts::mode_from_git(conflict.ours.mode).map_err(|error| {
        MergeError::Failed(format!("cannot serialize ours conflict file mode: {error}"))
    })?;
    let theirs_mode = conflicts::mode_from_git(conflict.theirs.mode).map_err(|error| {
        MergeError::Failed(format!(
            "cannot serialize theirs conflict file mode: {error}"
        ))
    })?;
    Ok(CarriedConflict {
        path: conflict.path.clone(),
        current_ref: Some(current),
        other_ref: Some(source),
        cls: vec![DEFAULT_CHANGELIST.to_owned()],
        base: encode_optional(conflict.base.bytes.as_deref()),
        ours: encode_optional(conflict.ours.bytes.as_deref()),
        theirs: encode_optional(conflict.theirs.bytes.as_deref()),
        base_mode,
        ours_mode,
        theirs_mode,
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

fn stage_resolved_transaction(
    context: &WorkspaceContext,
    transaction: &MergeTransaction,
) -> Result<(), MergeError> {
    let accepted = transaction.accepted_paths();
    if accepted.is_empty() {
        return Ok(());
    }
    for path in &accepted {
        validate_resolution_mode(&context.repository, path)?;
        let relative = Path::new(path);
        match context
            .repository
            .read_worktree_bytes(relative)
            .map_err(|error| MergeError::Failed(error.to_string()))?
        {
            Some(_) => {
                context
                    .repository
                    .stage_path(relative)
                    .map_err(|error| MergeError::Failed(error.to_string()))?;
            }
            None => {
                context
                    .repository
                    .remove_path(relative)
                    .map_err(|error| MergeError::Failed(error.to_string()))?;
            }
        }
    }
    Ok(())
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
    ours: Oid,
    theirs: Oid,
) -> Result<Vec<String>, MergeError> {
    let base_map = repository
        .list_tree(base)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let ours_map = repository
        .list_tree(ours)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let theirs_map = repository
        .list_tree(theirs)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let mut all = BTreeSet::new();
    all.extend(base_map.keys().cloned());
    all.extend(ours_map.keys().cloned());
    all.extend(theirs_map.keys().cloned());
    Ok(all
        .into_iter()
        .filter(|path| {
            base_map.get(path) != ours_map.get(path) || base_map.get(path) != theirs_map.get(path)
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
    incoming: &str,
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
        "current": current,
        "incoming": incoming,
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
    if args == ["continue"] || args == ["--continue"] {
        return Ok(MergeMode::Continue);
    }
    if args == ["abort"] || args == ["--abort"] {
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
            "-f" | "--force" if source.is_some() || !force => force = true,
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
mod tests {
    use super::{conflict_record, finalize_completed_remote_pull_index, MergeError};
    use crate::conflicts::SideRef;
    use crate::git_engine::{
        GitMergeConflict, GitMergeSide, GitRepository, TestBeforeIndexLockHookGuard,
    };
    use git2::{Repository, RepositoryInitOptions, Signature};
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use uuid::Uuid;

    struct UniqueTempRepository {
        root: PathBuf,
    }

    impl UniqueTempRepository {
        fn new() -> Result<Self, std::io::Error> {
            let root = std::env::temp_dir()
                .join("soda-merge-test")
                .join(Uuid::new_v4().to_string());
            fs::create_dir_all(&root)?;
            Ok(Self { root })
        }

        fn path(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for UniqueTempRepository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn completed_pull_recovery_rechecks_index_after_lock_boundary(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp_repo = UniqueTempRepository::new()?;
        let root = temp_repo.path();

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(root, &options)?;
        let mut config = repo.config()?;
        config.set_str("core.autocrlf", "false")?;
        config.set_str("core.eol", "lf")?;
        config.set_str("core.safecrlf", "false")?;
        config.set_str("user.name", "Relay Merge Regression")?;
        config.set_str("user.email", "relay-recovery@example.invalid")?;

        fs::write(root.join("conflicted.txt"), b"candidate conflicted bytes\n")?;
        fs::write(root.join("unrelated.txt"), b"stable unrelated\n")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("conflicted.txt"))?;
        index.add_path(Path::new("unrelated.txt"))?;
        index.write()?;
        let candidate_tree = repo.find_tree(index.write_tree()?)?;
        let signature = Signature::now("Relay Merge Regression", "relay-recovery@example.invalid")?;
        let candidate = repo.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "completed pull candidate",
            &candidate_tree,
            &[],
        )?;
        repo.set_head("refs/heads/main")?;
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))?;

        let index_path = root.join(".git").join("index");
        let index_before = fs::read(&index_path)?;
        let candidate_index_tree = GitRepository::discover(root)?.write_tree()?;
        let candidate_tree_id = candidate_index_tree;
        assert_ne!(candidate, git2::Oid::ZERO_SHA1);
        assert_eq!(repo.refname_to_id("refs/heads/main")?, candidate);
        assert_eq!(repo.head()?.target(), Some(candidate));

        let cleanup_marker = root.join("merge-cleanup-marker");
        fs::write(&cleanup_marker, b"cleanup remains unchanged\n")?;
        let cleanup_marker_before = fs::read(&cleanup_marker)?;
        let mut cleanup_called = false;

        let engine = GitRepository::discover(root)?;
        let injected = Rc::new(RefCell::new(None::<(Vec<u8>, git2::Oid)>));
        let hook_error = Rc::new(RefCell::new(None::<String>));
        let hook_root = root.to_path_buf();
        let injected_by_hook = Rc::clone(&injected);
        let hook_error_by_hook = Rc::clone(&hook_error);
        let _hook_guard = TestBeforeIndexLockHookGuard::new(move || {
            let operation: Result<(), Box<dyn std::error::Error>> = (|| {
                fs::write(
                    hook_root.join("conflicted.txt"),
                    b"later staged index bytes\n",
                )?;
                let hook_repo = Repository::open(&hook_root)?;
                let mut changed_index = hook_repo.index()?;
                changed_index.add_path(Path::new("conflicted.txt"))?;
                changed_index.write()?;
                let injected_bytes = fs::read(hook_root.join(".git").join("index"))?;
                let injected_tree = GitRepository::discover(&hook_root)?.write_tree()?;
                injected_by_hook.replace(Some((injected_bytes, injected_tree)));
                Ok(())
            })();
            if let Err(error) = operation {
                hook_error_by_hook.replace(Some(error.to_string()));
            }
        });
        let proved = finalize_completed_remote_pull_index(
            &engine,
            "main",
            candidate,
            candidate_tree_id,
            candidate_tree_id,
            &["conflicted.txt".to_owned()],
            || {
                cleanup_called = true;
                fs::remove_file(&cleanup_marker).map_err(|error| {
                    MergeError::Failed(format!("could not remove cleanup marker: {error}"))
                })
            },
        )?;

        if let Some(error) = hook_error.borrow().clone() {
            return Err(std::io::Error::other(error).into());
        }
        assert!(!proved);
        let index_after = fs::read(&index_path)?;
        let tree_after = GitRepository::discover(root)?.write_tree()?;
        let (injected_index, injected_tree) = injected.borrow().clone().ok_or_else(|| {
            std::io::Error::other("before-index hook must capture injected index and tree")
        })?;
        assert_eq!(index_after, injected_index);
        assert_eq!(tree_after, injected_tree);
        assert_ne!(index_after, index_before);
        assert_ne!(tree_after, candidate_tree_id);
        let unresolved = engine
            .list_index_entries()?
            .into_iter()
            .filter(|entry| (1..=3).contains(&entry.stage))
            .count();
        assert_eq!(unresolved, 0);
        assert_eq!(repo.refname_to_id("refs/heads/main")?, candidate);
        assert_eq!(repo.head()?.target(), Some(candidate));
        assert_eq!(fs::read(&cleanup_marker)?, cleanup_marker_before);
        assert!(!cleanup_called);
        Ok(())
    }

    fn side_ref(name: &str, current: bool) -> SideRef {
        SideRef {
            r#ref: format!("refs/heads/{name}"),
            name: name.to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current,
            commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn conflict_marker_scan_requires_marker_lines() {
        assert!(!crate::conflicts::contains_conflict_marker(
            b"let marker = b\"<<<<<<< current\\n\";\n"
        ));
        assert!(!crate::conflicts::contains_conflict_marker(
            b"marker.extend_from_slice(b\">>>>>>> incoming\\n\");\n"
        ));
        assert!(crate::conflicts::contains_conflict_marker(
            b"<<<<<<< current\nline\n=======\nother\n>>>>>>> incoming\n"
        ));
        assert!(crate::conflicts::contains_conflict_marker(
            b"<<<<<<< current\r\nline\r\n=======\r\nother\r\n>>>>>>> incoming\r\n"
        ));
    }

    #[test]
    fn conflict_record_reports_unsupported_mode_before_serialization() {
        let conflict = GitMergeConflict {
            path: "tracked.txt".to_owned(),
            base: GitMergeSide {
                oid: None,
                mode: Some(0o100664),
                bytes: Some(b"base\n".to_vec()),
            },
            ours: GitMergeSide {
                oid: None,
                mode: Some(0o100644),
                bytes: Some(b"ours\n".to_vec()),
            },
            theirs: GitMergeSide {
                oid: None,
                mode: Some(0o100644),
                bytes: Some(b"theirs\n".to_vec()),
            },
            marker_bytes: b"markers\n".to_vec(),
        };

        let error = conflict_record(
            &conflict,
            side_ref("main", true),
            side_ref("topic", false),
            "triple".to_owned(),
            "stream-merge",
            "2026-09-29T00:00:00.000Z",
        )
        .expect_err("unsupported mode must not produce a conflict record");
        assert!(matches!(
            error,
            MergeError::Failed(message)
                if message == "cannot serialize base conflict file mode: unsupported Git file mode 100664"
        ));
    }
}
