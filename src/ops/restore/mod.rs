use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::locks::{LockError, LockReleaseError};
use crate::sidecar::{self, PendingState, SidecarError};
use crate::snapshot::{
    assert_native_ownership_supported, assert_snapshot_ownership_supported,
    assert_workspace_ownership_supported, capture_snapshot, collect_workspace_entries,
    read_scoped_sidequests, SnapshotCaptureError, SnapshotCaptureInput,
};
use crate::undo::{
    read_snapshot_manifest, snapshot_path, validate_archive_path, HistoryRestoreTransaction,
    HistoryRestoreTransactionError, RecoveryPayload, SnapshotLabel, UndoError, UndoOperation,
    UndoSnapshotRef,
};

#[derive(Debug, Eq, PartialEq)]
pub struct SnapshotRestoreInput<'a> {
    pub snapshot_dir: &'a Path,
    pub workspace_root: &'a Path,
    pub repo_root: &'a Path,
    pub pending: &'a PendingState,
    pub sidequests_path: Option<&'a Path>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SnapshotRestoreReport {
    pub workspace_files: usize,
    pub worktree_files: usize,
    pub deleted_worktree_files: usize,
    pub sidequests_restored: bool,
    pub git_state_restored: bool,
    pub stream_refs_restored: usize,
}

#[derive(Debug, Deserialize)]
struct StreamsStateSnapshot {
    #[serde(default)]
    streams: BTreeMap<String, StreamStateSnapshot>,
}

#[derive(Debug, Deserialize)]
struct StreamStateSnapshot {
    tip: Option<String>,
}

#[derive(Debug)]
pub enum SnapshotRestoreError {
    Io { path: PathBuf, source: io::Error },
    InvalidReference { rel: String, reason: &'static str },
    InvalidGitState { reason: &'static str },
    Git(GitRepositoryError),
    StreamState { path: PathBuf, reason: String },
    Sidequests { path: PathBuf, reason: String },
    SidequestsLock(LockError),
    SidequestsLockRelease(LockReleaseError),
    SidequestsWrite(SidecarError),
    Manifest(crate::undo::UndoError),
    Snapshot(SnapshotCaptureError),
    Ownership(String),
}

impl fmt::Display for SnapshotRestoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(
                    formatter,
                    "could not restore snapshot path {}: {source}",
                    path.display()
                )
            }
            Self::InvalidReference { rel, reason } => {
                write!(formatter, "invalid snapshot reference {rel:?}: {reason}")
            }
            Self::InvalidGitState { reason } => {
                write!(formatter, "invalid snapshot Git state: {reason}")
            }
            Self::Git(error) => error.fmt(formatter),
            Self::StreamState { path, reason } => {
                write!(
                    formatter,
                    "invalid snapshot stream state at {}: {reason}",
                    path.display()
                )
            }
            Self::Sidequests { path, reason } => {
                write!(
                    formatter,
                    "could not restore sidequest registry {}: {reason}",
                    path.display()
                )
            }
            Self::SidequestsLock(error) => error.fmt(formatter),
            Self::SidequestsLockRelease(error) => error.fmt(formatter),
            Self::SidequestsWrite(error) => error.fmt(formatter),
            Self::Manifest(error) => error.fmt(formatter),
            Self::Snapshot(error) => error.fmt(formatter),
            Self::Ownership(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for SnapshotRestoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Manifest(error) => Some(error),
            Self::Snapshot(error) => Some(error),
            Self::Git(error) => Some(error),
            Self::SidequestsLock(error) => Some(error),
            Self::SidequestsLockRelease(error) => Some(error),
            Self::SidequestsWrite(error) => Some(error),
            Self::InvalidReference { .. }
            | Self::InvalidGitState { .. }
            | Self::StreamState { .. }
            | Self::Sidequests { .. }
            | Self::Ownership(_) => None,
        }
    }
}

impl From<UndoError> for SnapshotRestoreError {
    fn from(error: UndoError) -> Self {
        Self::Manifest(error)
    }
}

impl From<SnapshotCaptureError> for SnapshotRestoreError {
    fn from(error: SnapshotCaptureError) -> Self {
        Self::Snapshot(error)
    }
}

#[derive(Debug)]
pub enum HistoryRestoreExecutionError {
    SnapshotPathMismatch { expected: PathBuf, actual: PathBuf },
    Snapshot(SnapshotRestoreError),
    History(HistoryRestoreTransactionError),
}

impl fmt::Display for HistoryRestoreExecutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SnapshotPathMismatch { expected, actual } => write!(
                formatter,
                "restore snapshot path {} does not match prepared path {}",
                actual.display(),
                expected.display()
            ),
            Self::Snapshot(error) => error.fmt(formatter),
            Self::History(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for HistoryRestoreExecutionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Snapshot(error) => Some(error),
            Self::History(error) => Some(error),
            Self::SnapshotPathMismatch { .. } => None,
        }
    }
}

pub fn restore_snapshot_payload(
    input: &SnapshotRestoreInput<'_>,
) -> Result<SnapshotRestoreReport, SnapshotRestoreError> {
    restore_snapshot_payload_with_options(input, false)
}

pub fn restore_snapshot_payload_with_options(
    input: &SnapshotRestoreInput<'_>,
    preserve_unscoped_worktree: bool,
) -> Result<SnapshotRestoreReport, SnapshotRestoreError> {
    assert_native_ownership_supported(input.pending).map_err(SnapshotRestoreError::Ownership)?;
    assert_workspace_ownership_supported(input.workspace_root)
        .map_err(SnapshotRestoreError::Ownership)?;
    let manifest = read_snapshot_manifest(input.snapshot_dir)?;
    assert_snapshot_ownership_supported(input.snapshot_dir, &manifest)
        .map_err(SnapshotRestoreError::Ownership)?;
    restore_snapshot_payload_with_manifest(input, &manifest, preserve_unscoped_worktree)
}

struct PlannedCopy {
    rel: String,
    destination: PathBuf,
}

struct ValidatedRestorePlan {
    workspace_copies: Vec<PlannedCopy>,
    worktree_copies: Vec<PlannedCopy>,
    sidequests: Option<Vec<u8>>,
}

fn plan_payload_copy(
    payload: &RecoveryPayload,
    reference: &crate::undo::UndoSnapshotRef,
    prefix: &str,
    destination_root: &Path,
) -> Result<PlannedCopy, SnapshotRestoreError> {
    let _sample = crate::perf::sample("undo:plan-copy");
    validate_archive_path(&reference.rel)?;
    let relative = reference
        .rel
        .strip_prefix(prefix)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SnapshotRestoreError::InvalidReference {
            rel: reference.rel.clone(),
            reason: "reference has an unexpected archive prefix",
        })?;
    payload
        .require(&reference.rel)
        .map_err(|error| io_error(&payload.label(&reference.rel), error))?;
    let destination = join_archive_path(destination_root, relative);
    Ok(PlannedCopy {
        rel: reference.rel.clone(),
        destination,
    })
}

fn validate_restore_plan(
    input: &SnapshotRestoreInput<'_>,
    manifest: &crate::undo::SnapshotManifest,
    payload: &RecoveryPayload,
) -> Result<ValidatedRestorePlan, SnapshotRestoreError> {
    let _sample = crate::perf::sample("undo:check-plan");
    for relative in &manifest.deleted_worktree_files {
        validate_archive_path(relative)?;
    }
    let mut workspace_copies = Vec::with_capacity(manifest.workspace_files.len());
    for reference in &manifest.workspace_files {
        workspace_copies.push(plan_payload_copy(
            payload,
            reference,
            "workspace/",
            input.workspace_root,
        )?);
    }
    let mut worktree_copies = Vec::with_capacity(manifest.worktree_files.len());
    for reference in &manifest.worktree_files {
        worktree_copies.push(plan_payload_copy(
            payload,
            reference,
            "worktree/",
            input.repo_root,
        )?);
    }
    let sidequests = match input.sidequests_path {
        Some(_) => match manifest
            .sidequests
            .iter()
            .find(|reference| reference.rel == "sidequests.json")
        {
            Some(reference) => {
                validate_archive_path(&reference.rel)?;
                Some(
                    payload
                        .read(&reference.rel)
                        .map_err(|error| io_error(&payload.label(&reference.rel), error))?,
                )
            }
            None => None,
        },
        None => None,
    };
    Ok(ValidatedRestorePlan {
        workspace_copies,
        worktree_copies,
        sidequests,
    })
}

fn restore_snapshot_payload_with_manifest(
    input: &SnapshotRestoreInput<'_>,
    manifest: &crate::undo::SnapshotManifest,
    preserve_unscoped_worktree: bool,
) -> Result<SnapshotRestoreReport, SnapshotRestoreError> {
    restore_checked_payload(input, manifest, preserve_unscoped_worktree, &[], |_| Ok(()))
}

/// Checks everything first, then calls `start` with the kept files and changes the repository.
/// `saved_files` are the kept files of an interrupted run, which replace what is on disk now.
fn restore_checked_payload(
    input: &SnapshotRestoreInput<'_>,
    manifest: &crate::undo::SnapshotManifest,
    preserve_unscoped_worktree: bool,
    saved_files: &[(PathBuf, Vec<u8>)],
    start: impl FnOnce(&[(PathBuf, Vec<u8>)]) -> Result<(), UndoError>,
) -> Result<SnapshotRestoreReport, SnapshotRestoreError> {
    let _sample = crate::perf::sample("undo:restore-payload");
    if manifest.head.is_none()
        && manifest
            .ref_name
            .as_deref()
            .is_some_and(|name| !name.starts_with("refs/heads/"))
    {
        return Err(SnapshotRestoreError::InvalidGitState {
            reason: "a saved state without a commit requires a branch",
        });
    }
    let payload = RecoveryPayload::open(input.snapshot_dir)?;
    let plan = validate_restore_plan(input, manifest, &payload)?;
    let current_stream_refs = read_stream_refs(&input.workspace_root.join("streams.json"))?;
    let restored_stream_refs = read_snapshot_stream_refs(&payload, manifest)?;
    let git_repository = if manifest.head.is_some()
        || manifest.ref_name.is_some()
        || !current_stream_refs.is_empty()
        || !restored_stream_refs.is_empty()
    {
        Some(GitRepository::discover(input.repo_root).map_err(SnapshotRestoreError::Git)?)
    } else {
        None
    };
    if let Some(repository) = &git_repository {
        repository
            .validate_stream_refs(&current_stream_refs)
            .map_err(SnapshotRestoreError::Git)?;
        repository
            .validate_stream_refs(&restored_stream_refs)
            .map_err(SnapshotRestoreError::Git)?;
    }
    let mut preserved_keep_local: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    {
        let mut keep_local_paths = std::collections::BTreeSet::<PathBuf>::new();
        for changelist in input.pending.changelists.values() {
            for file in &changelist.files {
                if file.action == crate::remove_ops::UNTRACK_ACTION {
                    let declared = PathBuf::from(&file.workspace_path);
                    let target = if declared.is_absolute() {
                        declared
                    } else {
                        input.repo_root.join(declared)
                    };
                    keep_local_paths.insert(target);
                }
            }
        }
        for reference in &manifest.workspace_files {
            if reference.rel.ends_with("/pending.json") || reference.rel == "workspace/pending.json"
            {
                // INVARIANT: An unreadable list stops the restore. Without the list, moving HEAD
                // can delete files that the user stopped tracking but kept.
                let label = payload.label(&reference.rel);
                let bytes = payload
                    .read(&reference.rel)
                    .map_err(|error| io_error(&label, error))?;
                let restored_pending = crate::sidecar::parse_pending(&label, &bytes)
                    .map_err(|error| SnapshotRestoreError::Manifest(UndoError::Sidecar(error)))?;
                for changelist in restored_pending.changelists.values() {
                    for file in &changelist.files {
                        if file.action == crate::remove_ops::UNTRACK_ACTION {
                            let declared = PathBuf::from(&file.workspace_path);
                            let target = if declared.is_absolute() {
                                declared
                            } else {
                                input.repo_root.join(declared)
                            };
                            keep_local_paths.insert(target);
                        }
                    }
                }
            }
        }
        for (path, bytes) in saved_files {
            keep_local_paths.remove(path);
            preserved_keep_local.push((path.clone(), bytes.clone()));
        }
        for path in keep_local_paths {
            if let Ok(bytes) = fs::read(&path) {
                preserved_keep_local.push((path, bytes));
            }
        }
    }
    start(&preserved_keep_local)?;
    let git_state_restored = match (manifest.head.as_deref(), manifest.ref_name.as_deref()) {
        (Some(head), ref_name) => {
            let repository =
                git_repository
                    .as_ref()
                    .ok_or(SnapshotRestoreError::InvalidGitState {
                        reason: "a recorded HEAD requires a repository",
                    })?;
            let current = repository.info();
            if !preserve_unscoped_worktree
                || current.head.as_deref() != Some(head)
                || current.head_name.as_deref() != ref_name
            {
                let mut cleared = Vec::with_capacity(preserved_keep_local.len());
                for (path, _) in &preserved_keep_local {
                    if path.exists() {
                        if let Err(source) = fs::remove_file(path) {
                            for (restored_path, bytes) in &preserved_keep_local {
                                if cleared.contains(restored_path) {
                                    let _ = fs::write(restored_path, bytes);
                                }
                            }
                            return Err(io_error(path, source));
                        }
                        cleared.push(path.clone());
                    }
                }
                let head_result = repository.restore_head(head, ref_name);
                for (path, bytes) in &preserved_keep_local {
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
                    }
                    fs::write(path, bytes).map_err(|source| io_error(path, source))?;
                }
                head_result.map_err(SnapshotRestoreError::Git)?;
            }
            true
        }
        (None, None) => false,
        (None, Some(ref_name)) => {
            let repository =
                git_repository
                    .as_ref()
                    .ok_or(SnapshotRestoreError::InvalidGitState {
                        reason: "a recorded branch requires a repository",
                    })?;
            let current = repository.info();
            if current.head.is_some() || current.head_name.as_deref() != Some(ref_name) {
                repository
                    .restore_unborn_head(ref_name)
                    .map_err(SnapshotRestoreError::Git)?;
            }
            true
        }
    };
    let manifest_deleted_worktree_files =
        remove_manifest_deletes(input.repo_root, &manifest.deleted_worktree_files)?;
    let expected_workspace: HashSet<&str> = manifest
        .workspace_files
        .iter()
        .map(|reference| reference.rel.as_str())
        .collect();
    for entry in collect_workspace_entries(input.workspace_root)? {
        if !expected_workspace.contains(entry.name.as_str()) {
            fs::remove_file(&entry.source_path)
                .map_err(|source| io_error(&entry.source_path, source))?;
        }
    }

    for copy in &plan.workspace_copies {
        copy_payload(&payload, copy)?;
    }
    let stream_refs_restored = match &git_repository {
        Some(repository) => repository
            .restore_stream_refs(&current_stream_refs, &restored_stream_refs)
            .map_err(SnapshotRestoreError::Git)?,
        None => 0,
    };
    // Stat data only saves work for the next status, so a failure must not fail the restore.
    let mut index_stats = git_repository
        .as_ref()
        .and_then(|repository| repository.rewritten_index_stats().ok());
    for copy in &plan.worktree_copies {
        let (bytes, metadata) = copy_payload(&payload, copy)?;
        if let (Some(stats), Some(path)) = (&mut index_stats, copy.rel.strip_prefix("worktree/")) {
            stats.add(path, &bytes, &metadata);
        }
    }
    if let Some(stats) = index_stats {
        let _ = stats.write();
    }

    let deleted_worktree_files =
        manifest_deleted_worktree_files + remove_pending_deletes(input.repo_root, input.pending)?;
    let sidequests_restored = match (input.sidequests_path, plan.sidequests.as_deref()) {
        (Some(destination), Some(bytes)) => {
            restore_scoped_sidequests_from_bytes(
                &payload.label("sidequests.json"),
                bytes,
                destination,
                input.repo_root,
                crate::locks::LockOptions::default(),
            )?;
            true
        }
        _ => false,
    };

    Ok(SnapshotRestoreReport {
        workspace_files: manifest.workspace_files.len(),
        worktree_files: manifest.worktree_files.len(),
        deleted_worktree_files,
        sidequests_restored,
        git_state_restored,
        stream_refs_restored,
    })
}

pub fn restore_history_transaction(
    transaction: HistoryRestoreTransaction,
    input: &SnapshotRestoreInput<'_>,
) -> Result<(SnapshotRestoreReport, UndoOperation), HistoryRestoreExecutionError> {
    restore_history_transaction_with_options(transaction, input, false)
}

pub fn restore_history_transaction_with_options(
    mut transaction: HistoryRestoreTransaction,
    input: &SnapshotRestoreInput<'_>,
    preserve_unscoped_worktree: bool,
) -> Result<(SnapshotRestoreReport, UndoOperation), HistoryRestoreExecutionError> {
    let _sample = crate::perf::sample("undo:restore");
    let expected_snapshot = transaction.plan().snapshot_dir.clone();
    if input.snapshot_dir != expected_snapshot {
        return Err(HistoryRestoreExecutionError::SnapshotPathMismatch {
            expected: expected_snapshot,
            actual: input.snapshot_dir.to_path_buf(),
        });
    }
    assert_native_ownership_supported(input.pending)
        .and_then(|()| assert_workspace_ownership_supported(input.workspace_root))
        .and_then(|()| {
            assert_snapshot_ownership_supported(input.snapshot_dir, &transaction.plan().manifest)
        })
        .map_err(SnapshotRestoreError::Ownership)
        .map_err(HistoryRestoreExecutionError::Snapshot)?;
    if transaction.requires_drift_snapshot() {
        let current_snapshot = capture_current_drift_snapshot(&transaction, input)?;
        transaction
            .attach_drift_snapshot(current_snapshot)
            .map_err(HistoryRestoreExecutionError::History)?;
    }
    let report = restore_checked_payload(
        input,
        &transaction.plan().manifest,
        preserve_unscoped_worktree,
        transaction.saved_files(),
        |kept| transaction.start(input.pending, kept),
    )
    .map_err(HistoryRestoreExecutionError::Snapshot)?;
    let operation = transaction
        .complete_after_restore()
        .map_err(HistoryRestoreExecutionError::History)?;
    Ok((report, operation))
}

fn capture_current_drift_snapshot(
    transaction: &HistoryRestoreTransaction,
    input: &SnapshotRestoreInput<'_>,
) -> Result<UndoSnapshotRef, HistoryRestoreExecutionError> {
    let _sample = crate::perf::sample("undo:capture-drift");
    let operation = &transaction.plan().operation;
    let snapshot_dir = snapshot_path(
        input.workspace_root,
        &operation.event_id,
        SnapshotLabel::Current,
    )
    .map_err(SnapshotRestoreError::Manifest)
    .map_err(HistoryRestoreExecutionError::Snapshot)?;
    let sidequests_json = match input.sidequests_path {
        Some(path) => read_scoped_sidequests(path, input.repo_root)
            .map_err(SnapshotRestoreError::from)
            .map_err(HistoryRestoreExecutionError::Snapshot)?,
        None => Vec::new(),
    };
    let repository = match GitRepository::discover(input.repo_root) {
        Ok(repository) => Some(repository),
        Err(GitRepositoryError::Discover(details)) if details.code == "NotFound" => None,
        Err(error) => {
            return Err(HistoryRestoreExecutionError::Snapshot(
                SnapshotRestoreError::Snapshot(SnapshotCaptureError::Git(error)),
            ));
        }
    };
    let manifest = capture_snapshot(
        &snapshot_dir,
        &SnapshotCaptureInput {
            workspace_root: input.workspace_root,
            repo_root: input.repo_root,
            worktree: &operation.worktree,
            head: repository
                .as_ref()
                .and_then(|repository| repository.info().head.as_deref()),
            ref_name: repository
                .as_ref()
                .and_then(|repository| repository.info().head_name.as_deref()),
            created_at: &operation.recorded_at,
            pending: input.pending,
            sidequests_json: &sidequests_json,
            state_info: None,
        },
    )
    .map_err(SnapshotRestoreError::Snapshot)
    .map_err(HistoryRestoreExecutionError::Snapshot)?;
    Ok(UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel: "snapshot".to_owned(),
        state_hash: manifest.state_hash,
    })
}

#[cfg(test)]
fn restore_scoped_sidequests_with_options(
    snapshot_dir: &Path,
    reference: &crate::undo::UndoSnapshotRef,
    destination: &Path,
    repo_root: &Path,
    options: crate::locks::LockOptions,
) -> Result<(), SnapshotRestoreError> {
    validate_archive_path(&reference.rel)?;
    let payload = RecoveryPayload::open(snapshot_dir)?;
    let label = payload.label(&reference.rel);
    let bytes = payload
        .read(&reference.rel)
        .map_err(|error| io_error(&label, error))?;
    restore_scoped_sidequests_from_bytes(&label, &bytes, destination, repo_root, options)
}

fn restore_scoped_sidequests_from_bytes(
    source: &Path,
    bytes: &[u8],
    destination: &Path,
    repo_root: &Path,
    options: crate::locks::LockOptions,
) -> Result<(), SnapshotRestoreError> {
    let snapshot_registry = parse_sidequests_registry(source, bytes)?;
    let profile_dir = destination.parent().unwrap_or_else(|| Path::new("."));
    let resource = crate::locks::LockResource::global_sidequest_registry(profile_dir);
    let mut lock = crate::locks::acquire_resource(&resource, options)
        .map_err(SnapshotRestoreError::SidequestsLock)?;
    let operation = (|| {
        let mut registry = match fs::read(destination) {
            Ok(bytes) => parse_sidequests_registry(destination, &bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut registry = Map::new();
                registry.insert("version".to_owned(), Value::from(2_u64));
                registry.insert("sidequests".to_owned(), Value::Object(Map::new()));
                registry
            }
            Err(source) => return Err(io_error(destination, source)),
        };
        let mut live_sidequests = registry
            .remove("sidequests")
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        live_sidequests.retain(|_, entry| !entry_repo_matches(entry, repo_root));
        let snapshot_sidequests = snapshot_registry
            .get("sidequests")
            .and_then(Value::as_object)
            .ok_or_else(|| SnapshotRestoreError::Sidequests {
                path: source.to_path_buf(),
                reason: "registry sidequests must be a JSON object".to_owned(),
            })?;
        for (name, entry) in snapshot_sidequests {
            let mut entry = entry.clone();
            if let Some(entry_object) = entry.as_object_mut() {
                entry_object.insert(
                    "repoRoot".to_owned(),
                    Value::String(repo_root.to_string_lossy().into_owned()),
                );
            }
            live_sidequests.insert(name.clone(), entry);
        }
        registry.insert("version".to_owned(), Value::from(2_u64));
        registry.insert("sidequests".to_owned(), Value::Object(live_sidequests));
        sidecar::write_json_atomic(destination, &Value::Object(registry))
            .map_err(SnapshotRestoreError::SidequestsWrite)
    })();
    let release = lock.release();
    match (operation, release) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(operation), Ok(())) => Err(operation),
        (Ok(()), Err(release)) => Err(SnapshotRestoreError::SidequestsLockRelease(release)),
        (Err(operation), Err(release)) => Err(SnapshotRestoreError::Sidequests {
            path: destination.to_path_buf(),
            reason: format!("{operation}; lock release failed: {release}"),
        }),
    }
}

fn parse_sidequests_registry(
    path: &Path,
    bytes: &[u8],
) -> Result<Map<String, Value>, SnapshotRestoreError> {
    let parsed: Value =
        serde_json::from_slice(bytes).map_err(|error| SnapshotRestoreError::Sidequests {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| SnapshotRestoreError::Sidequests {
            path: path.to_path_buf(),
            reason: "registry must be a JSON object".to_owned(),
        })?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| SnapshotRestoreError::Sidequests {
            path: path.to_path_buf(),
            reason: "registry version must be an integer".to_owned(),
        })?;
    if version != 2 {
        return Err(SnapshotRestoreError::Sidequests {
            path: path.to_path_buf(),
            reason: format!("registry version {version} is unsupported; expected 2"),
        });
    }
    let mut registry = object.clone();
    let sidequests = match registry.remove("sidequests") {
        Some(value) => {
            value
                .as_object()
                .cloned()
                .ok_or_else(|| SnapshotRestoreError::Sidequests {
                    path: path.to_path_buf(),
                    reason: "registry sidequests must be a JSON object".to_owned(),
                })?
        }
        None => Map::new(),
    };
    for (name, entry) in &sidequests {
        if !entry_has_repo_root(entry) {
            return Err(SnapshotRestoreError::Sidequests {
                path: path.to_path_buf(),
                reason: format!("entry {name:?} is missing a non-empty repoRoot"),
            });
        }
    }
    registry.insert("version".to_owned(), Value::from(2_u64));
    registry.insert("sidequests".to_owned(), Value::Object(sidequests));
    Ok(registry)
}

fn entry_has_repo_root(entry: &Value) -> bool {
    entry
        .as_object()
        .and_then(|object| object.get("repoRoot"))
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

fn entry_repo_matches(entry: &Value, repo_root: &Path) -> bool {
    let Some(entry_repo_root) = entry
        .as_object()
        .and_then(|object| object.get("repoRoot"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let left = fs::canonicalize(entry_repo_root).unwrap_or_else(|_| PathBuf::from(entry_repo_root));
    let right = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

fn read_stream_refs(path: &Path) -> Result<BTreeMap<String, String>, SnapshotRestoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(source) => return Err(io_error(path, source)),
    };
    stream_refs_from_bytes(path, &bytes)
}

fn read_snapshot_stream_refs(
    payload: &RecoveryPayload,
    manifest: &crate::undo::SnapshotManifest,
) -> Result<BTreeMap<String, String>, SnapshotRestoreError> {
    let Some(reference) = manifest
        .workspace_files
        .iter()
        .find(|reference| reference.rel == "workspace/streams.json")
    else {
        return Ok(BTreeMap::new());
    };
    validate_archive_path(&reference.rel)?;
    let label = payload.label(&reference.rel);
    let bytes = payload
        .read(&reference.rel)
        .map_err(|error| io_error(&label, error))?;
    stream_refs_from_bytes(&label, &bytes)
}

fn stream_refs_from_bytes(
    path: &Path,
    bytes: &[u8],
) -> Result<BTreeMap<String, String>, SnapshotRestoreError> {
    let state = serde_json::from_slice::<StreamsStateSnapshot>(bytes).map_err(|source| {
        SnapshotRestoreError::StreamState {
            path: path.to_path_buf(),
            reason: source.to_string(),
        }
    })?;
    let mut refs = BTreeMap::new();
    for (name, stream) in state.streams {
        if name == "default" {
            continue;
        }
        if let Some(tip) = stream.tip {
            refs.insert(name, tip);
        }
    }
    Ok(refs)
}

fn copy_payload(
    payload: &RecoveryPayload,
    copy: &PlannedCopy,
) -> Result<(Vec<u8>, fs::Metadata), SnapshotRestoreError> {
    let _sample = crate::perf::sample("undo:copy-file");
    let destination = &copy.destination;
    let bytes = payload
        .read(&copy.rel)
        .map_err(|error| io_error(&payload.label(&copy.rel), error))?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
    }
    // INVARIANT: The metadata comes from the handle that wrote the bytes, so an edit by another
    // program after the write still shows as a change.
    let metadata = fs::File::create(destination)
        .and_then(|mut file| {
            file.write_all(&bytes)?;
            file.metadata()
        })
        .map_err(|error| io_error(destination, error))?;
    Ok((bytes, metadata))
}

fn remove_pending_deletes(
    repo_root: &Path,
    pending: &PendingState,
) -> Result<usize, SnapshotRestoreError> {
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let mut removed = 0;
    for changelist in pending.changelists.values() {
        for file in &changelist.files {
            if file.action != "delete" {
                continue;
            }
            let declared = PathBuf::from(&file.workspace_path);
            let candidate = if declared.is_absolute() || declared.exists() {
                declared
            } else {
                repo_root.join(declared)
            };
            if !candidate.exists() {
                continue;
            }
            let canonical =
                fs::canonicalize(&candidate).map_err(|source| io_error(&candidate, source))?;
            let Ok(relative) = canonical.strip_prefix(&canonical_root) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                continue;
            }
            fs::remove_file(&candidate).map_err(|source| io_error(&candidate, source))?;
            removed += 1;
        }
    }
    Ok(removed)
}

fn remove_manifest_deletes(
    repo_root: &Path,
    deleted_paths: &[String],
) -> Result<usize, SnapshotRestoreError> {
    let _sample = crate::perf::sample("undo:remove-files");
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let mut removed = 0;
    for relative in deleted_paths {
        validate_archive_path(relative)?;
        let candidate = join_archive_path(repo_root, relative);
        if !candidate.exists() {
            continue;
        }
        let canonical =
            fs::canonicalize(&candidate).map_err(|source| io_error(&candidate, source))?;
        let Ok(relative_canonical) = canonical.strip_prefix(&canonical_root) else {
            continue;
        };
        if relative_canonical.as_os_str().is_empty() {
            continue;
        }
        // Avoid removing a case-only sibling whose on-disk casing differs from the deleted path.
        let actual_relative = relative_canonical
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/");
        if actual_relative != *relative {
            continue;
        }
        fs::remove_file(&candidate).map_err(|source| io_error(&candidate, source))?;
        // Prune empty parent directories inside repo_root so case-only directory renames can
        // recreate directories with their original NTFS casing on undo/redo.
        let mut parent = candidate.parent();
        while let Some(dir) = parent {
            if dir == repo_root {
                break;
            }
            if fs::remove_dir(dir).is_err() {
                break;
            }
            parent = dir.parent();
        }
        removed += 1;
    }
    Ok(removed)
}

fn join_archive_path(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(root.to_path_buf(), |path, component| path.join(component))
}

fn io_error(path: &Path, source: io::Error) -> SnapshotRestoreError {
    SnapshotRestoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests;
