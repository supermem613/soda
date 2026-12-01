use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::conflicts::{self, CarriedConflict, CarriedConflictStore};
use crate::git_engine::{rel_repo_path, GitFileMode, GitRepository};
use crate::locks::{self, GuardedError};
use crate::merge;
use crate::resolution_cache;
use crate::review_conflict_chunks::{chunks_of, ChunkProjection, ConflictChunk};
use crate::workspace_init::cli_workspace;
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum ResolveError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ResolveError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedConflictGuard {
    pub conflict_fingerprint: String,
    pub decisions_fingerprint: String,
    pub expected_worktree_sha256: Option<String>,
    pub expected_unresolved_chunks: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedResolutionInput {
    pub file: String,
    pub guard: StagedConflictGuard,
    pub resolved_bytes: Option<Vec<u8>>,
    pub resolved_chunks: Vec<String>,
    pub provenance: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    let sum = digest.finalize();
    let mut out = String::with_capacity(sum.len() * 2);
    for byte in sum {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn conflict_source_fingerprint(conflict: &CarriedConflict) -> String {
    if let Some(hash) = conflict
        .triple_hash
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return hash.to_owned();
    }
    let mut digest = Sha256::new();
    for field in [
        conflict.base.as_deref(),
        conflict.ours.as_deref(),
        conflict.theirs.as_deref(),
        conflict.base_mode.as_deref(),
        conflict.ours_mode.as_deref(),
        conflict.theirs_mode.as_deref(),
    ] {
        match field {
            Some(value) => {
                digest.update([1u8]);
                digest.update((value.len() as u64).to_le_bytes());
                digest.update(value.as_bytes());
            }
            None => digest.update([0u8]),
        }
    }
    let sum = digest.finalize();
    let mut out = String::with_capacity(sum.len() * 2);
    for byte in sum {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn conflict_decisions_fingerprint(conflict: &CarriedConflict) -> String {
    let mut digest = Sha256::new();
    if let Some(decisions) = &conflict.decisions {
        for (chunk_id, decision) in decisions {
            digest.update((chunk_id.len() as u64).to_le_bytes());
            digest.update(chunk_id.as_bytes());
            digest.update((decision.kind.len() as u64).to_le_bytes());
            digest.update(decision.kind.as_bytes());
            digest.update((decision.r#ref.len() as u64).to_le_bytes());
            digest.update(decision.r#ref.as_bytes());
        }
    }
    let sum = digest.finalize();
    let mut out = String::with_capacity(sum.len() * 2);
    for byte in sum {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn capture_staged_conflict_guard(
    conflict: &CarriedConflict,
    worktree_bytes: Option<&[u8]>,
) -> Result<StagedConflictGuard, ResolveError> {
    let base = decode_carried_side(conflict.base.as_deref())?;
    let ours = decode_carried_side(conflict.ours.as_deref())?;
    let theirs = decode_carried_side(conflict.theirs.as_deref())?;
    let parsed = chunks_of(base.as_deref(), ours.as_deref(), theirs.as_deref())
        .map_err(ResolveError::Failed)?;
    let expected_unresolved_chunks = parsed
        .chunks
        .into_iter()
        .filter_map(|chunk| match chunk {
            ConflictChunk::Conflict { id, .. } => {
                let already_decided = conflict
                    .decisions
                    .as_ref()
                    .is_some_and(|decisions| decisions.contains_key(&id));
                (!already_decided).then_some(id)
            }
            ConflictChunk::Stable { .. } => None,
        })
        .collect();
    Ok(StagedConflictGuard {
        conflict_fingerprint: conflict_source_fingerprint(conflict),
        decisions_fingerprint: conflict_decisions_fingerprint(conflict),
        expected_worktree_sha256: worktree_bytes.map(sha256_hex),
        expected_unresolved_chunks,
    })
}

fn detect_line_endings_across<'a>(sides: impl IntoIterator<Item = &'a [u8]>) -> &'static str {
    let mut crlf = false;
    let mut lf = false;
    for bytes in sides {
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                if index > 0 && bytes[index - 1] == b'\r' {
                    crlf = true;
                } else {
                    lf = true;
                }
            }
        }
    }
    match (crlf, lf) {
        (true, true) => "MIXED",
        (true, false) => "CRLF",
        _ => "LF",
    }
}

pub fn inspect_staged_conflict(
    repo_root: &Path,
    workspace_dir: &Path,
    worktree: &str,
    relative: &str,
) -> Result<Option<soda_ui_contract::NativeStagedConflict>, ResolveError> {
    let paths = WorkspacePaths::new(workspace_dir);
    let conflict_path = paths.conflicts_path(worktree);
    let (store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let Some(record) = existed
        .then(|| {
            store
                .conflicts
                .iter()
                .find(|conflict| conflict.path == relative)
        })
        .flatten()
    else {
        return Ok(None);
    };
    let repository = GitRepository::discover(repo_root)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let snapshot = capture_worktree_snapshot(&repository, repo_root, relative)?;
    let guard = capture_staged_conflict_guard(record, snapshot.bytes.as_deref())?;
    let base = decode_carried_side(record.base.as_deref())?;
    let ours = decode_carried_side(record.ours.as_deref())?;
    let theirs = decode_carried_side(record.theirs.as_deref())?;

    let has_symlink_mode = snapshot.mode == Some(0o120000)
        || [
            record.ours_mode.as_deref(),
            record.theirs_mode.as_deref(),
            record.base_mode.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|mode| mode == "120000");

    let non_utf8_reason = if has_symlink_mode {
        Some("Symlink conflict cannot be edited as text.".to_owned())
    } else if [
        base.as_deref(),
        ours.as_deref(),
        theirs.as_deref(),
        snapshot.bytes.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|bytes| bytes.contains(&0) || std::str::from_utf8(bytes).is_err())
    {
        Some("Binary or non-UTF-8 conflict content cannot be edited as text.".to_owned())
    } else {
        None
    };
    let editable_utf8 = non_utf8_reason.is_none();
    let has_utf8_bom = [
        ours.as_deref(),
        base.as_deref(),
        theirs.as_deref(),
        snapshot.bytes.as_deref(),
    ]
    .into_iter()
    .flatten()
    .next()
    .is_some_and(|bytes| bytes.starts_with(&[0xEF, 0xBB, 0xBF]));

    let line_ending = if editable_utf8 {
        detect_line_endings_across(
            [
                ours.as_deref(),
                base.as_deref(),
                theirs.as_deref(),
                snapshot.bytes.as_deref(),
            ]
            .into_iter()
            .flatten(),
        )
        .to_owned()
    } else {
        "LF".to_owned()
    };

    let mut segments = Vec::new();
    if editable_utf8 {
        let parsed = chunks_of(base.as_deref(), ours.as_deref(), theirs.as_deref())
            .map_err(ResolveError::Failed)?;
        let mut unresolved_ordinal = 0u64;
        for chunk in parsed.chunks {
            match chunk {
                ConflictChunk::Stable { bytes } => {
                    let text = String::from_utf8(bytes).map_err(|_| {
                        ResolveError::Failed(
                            "unexpected non-UTF-8 stable conflict segment".to_owned(),
                        )
                    })?;
                    segments.push(soda_ui_contract::NativeConflictSegment::Stable { text });
                }
                ConflictChunk::Conflict {
                    id,
                    base: chunk_base,
                    ours: chunk_ours,
                    theirs: chunk_theirs,
                } => {
                    let base_text =
                        chunk_base.map(String::from_utf8).transpose().map_err(|_| {
                            ResolveError::Failed("unexpected non-UTF-8 base chunk".to_owned())
                        })?;
                    let ours_text =
                        chunk_ours.map(String::from_utf8).transpose().map_err(|_| {
                            ResolveError::Failed("unexpected non-UTF-8 ours chunk".to_owned())
                        })?;
                    let theirs_text =
                        chunk_theirs
                            .map(String::from_utf8)
                            .transpose()
                            .map_err(|_| {
                                ResolveError::Failed("unexpected non-UTF-8 theirs chunk".to_owned())
                            })?;
                    let decided = record
                        .decisions
                        .as_ref()
                        .and_then(|decisions| decisions.get(&id))
                        .map(|decision| match decision.r#ref.as_str() {
                            "base" => base_text.clone().unwrap_or_default(),
                            "ours" => ours_text.clone().unwrap_or_default(),
                            "theirs" => theirs_text.clone().unwrap_or_default(),
                            _ => String::new(),
                        });
                    let ordinal = if decided.is_none() {
                        let current = unresolved_ordinal;
                        unresolved_ordinal += 1;
                        current
                    } else {
                        0
                    };
                    segments.push(soda_ui_contract::NativeConflictSegment::Conflict {
                        id,
                        ordinal,
                        base: base_text,
                        ours: ours_text,
                        theirs: theirs_text,
                        decided,
                    });
                }
            }
        }
    }

    Ok(Some(soda_ui_contract::NativeStagedConflict {
        guard: soda_ui_contract::NativeStagedConflictGuard {
            conflict_fingerprint: guard.conflict_fingerprint,
            decisions_fingerprint: guard.decisions_fingerprint,
            expected_worktree_sha256: guard.expected_worktree_sha256,
            expected_unresolved_chunks: guard.expected_unresolved_chunks,
        },
        segments,
        whole_file_ours: ours,
        whole_file_theirs: theirs,
        whole_file_base: base,
        editable_utf8,
        has_utf8_bom,
        line_ending,
        non_utf8_reason,
    }))
}

pub fn apply_staged_resolution(
    requested_root: &Path,
    input: &StagedResolutionInput,
) -> Result<Value, ResolveError> {
    crate::snapshot::assert_native_ownership_before_context(requested_root)
        .map_err(ResolveError::Failed)?;
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let repo_root = repository.info().worktree.as_deref().ok_or_else(|| {
        ResolveError::Failed("staged resolution requires a non-bare repository".to_owned())
    })?;
    let path = Path::new(&input.file);
    let relative = input.file.replace('\\', "/");
    if path.is_absolute()
        || relative.is_empty()
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(ResolveError::Invalid(
            "staged resolution requires a repository-relative file path".to_owned(),
        ));
    }
    if !repo_root.join(".sd").exists() {
        return Err(ResolveError::Failed(
            "staged resolution requires an adopted Soda workspace".to_owned(),
        ));
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ResolveError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    let context = cli_workspace(requested_root, timestamp)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    run_locked(&context.store.lock_path(), || {
        apply_staged_resolution_locked(
            &context.repository,
            &paths,
            &context.worktree,
            repo_root,
            &relative,
            input,
        )
    })
}

pub(crate) fn apply_staged_resolution_locked(
    repository: &GitRepository,
    paths: &WorkspacePaths,
    worktree: &str,
    repo_root: &Path,
    relative: &str,
    input: &StagedResolutionInput,
) -> Result<Value, ResolveError> {
    apply_staged_resolution_locked_with_writer(
        repository,
        paths,
        worktree,
        repo_root,
        relative,
        input,
        |path, store| {
            conflicts::write_conflict_store_state(path, store)
                .map_err(|error| ResolveError::Failed(error.to_string()))
        },
    )
}

fn apply_staged_resolution_locked_with_writer<F>(
    repository: &GitRepository,
    paths: &WorkspacePaths,
    worktree: &str,
    repo_root: &Path,
    relative: &str,
    input: &StagedResolutionInput,
    write_store: F,
) -> Result<Value, ResolveError>
where
    F: FnMut(&Path, &CarriedConflictStore) -> Result<(), ResolveError>,
{
    assert_no_carry_journal(paths, worktree)?;
    let conflict_path = paths.conflicts_path(worktree);
    let (mut store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let index = store
        .conflicts
        .iter()
        .position(|conflict| conflict.path == relative)
        .filter(|_| existed)
        .ok_or_else(|| {
            ResolveError::Invalid(format!(
                "conflict at {relative} was already finalized or removed; refresh before applying"
            ))
        })?;
    let record = store.conflicts[index].clone();
    if record.view_flushed == Some(false) {
        return Err(ResolveError::Invalid(format!(
            "unflushed conflict view for {relative}; refresh before applying"
        )));
    }

    let snapshot = capture_worktree_snapshot(repository, repo_root, relative)?;
    if snapshot.mode == Some(0o120000) {
        return Err(ResolveError::Invalid(format!(
            "staged resolution requires a regular worktree file: {relative}"
        )));
    }
    let live_guard = capture_staged_conflict_guard(&record, snapshot.bytes.as_deref())?;
    if live_guard.conflict_fingerprint != input.guard.conflict_fingerprint {
        return Err(ResolveError::Invalid(format!(
            "conflict sources changed for {relative}; refresh and re-stage before applying"
        )));
    }
    if live_guard.decisions_fingerprint != input.guard.decisions_fingerprint {
        return Err(ResolveError::Invalid(format!(
            "conflict decisions changed for {relative}; refresh and re-stage before applying"
        )));
    }
    if live_guard.expected_worktree_sha256 != input.guard.expected_worktree_sha256 {
        return Err(ResolveError::Invalid(format!(
            "worktree file {relative} changed externally; refresh before applying"
        )));
    }
    if live_guard.expected_unresolved_chunks != input.guard.expected_unresolved_chunks {
        return Err(ResolveError::Invalid(format!(
            "unresolved conflict chunks changed for {relative}; refresh before applying"
        )));
    }

    let expected_set: BTreeSet<&str> = live_guard
        .expected_unresolved_chunks
        .iter()
        .map(String::as_str)
        .collect();
    let provided_set: BTreeSet<&str> = input.resolved_chunks.iter().map(String::as_str).collect();
    let missing: Vec<&str> = expected_set.difference(&provided_set).copied().collect();
    if !missing.is_empty() {
        return Err(ResolveError::Invalid(format!(
            "staged resolution for {relative} is incomplete; unresolved chunks remain: {}",
            missing.join(", ")
        )));
    }
    let unknown: Vec<&str> = provided_set.difference(&expected_set).copied().collect();
    if !unknown.is_empty() {
        return Err(ResolveError::Invalid(format!(
            "staged resolution for {relative} references unknown or already-resolved chunks: {}",
            unknown.join(", ")
        )));
    }

    if input
        .resolved_bytes
        .as_deref()
        .is_some_and(conflicts::contains_conflict_marker)
    {
        return Err(ResolveError::Invalid(format!(
            "conflict markers remain in staged resolution for {relative}"
        )));
    }

    let mode = if input.resolved_bytes.is_some() {
        let fallback_mode = conflicts::mode_to_git(
            record
                .ours_mode
                .as_deref()
                .or(record.theirs_mode.as_deref())
                .or(record.base_mode.as_deref()),
        )
        .map_err(ResolveError::Failed)?;
        let candidate = snapshot.mode.or(fallback_mode).or(Some(0o100644));
        regular_worktree_mode(candidate, true, relative)?
    } else {
        None
    };

    let provenance = if input.provenance.trim().is_empty() {
        "staged-resolve"
    } else {
        input.provenance.trim()
    };

    commit_carried_resolution_with_writer(
        CarriedResolutionCommit {
            paths,
            repo_root,
            conflict_path: &conflict_path,
            relative,
            store: &mut store,
            index,
            snapshot: &snapshot,
            write_worktree: true,
            resolved_bytes: input.resolved_bytes.as_deref(),
            mode,
            triple_hash: record.triple_hash.as_deref(),
            whole_provenance: provenance,
            chunk_updates: &[],
        },
        write_store,
    )?;

    Ok(json!([{
        "status": "resolved",
        "path": relative,
        "accepted": provenance,
        "chunks": expected_set.len(),
    }]))
}

struct CarriedResolutionCommit<'a> {
    paths: &'a WorkspacePaths,
    repo_root: &'a Path,
    conflict_path: &'a Path,
    relative: &'a str,
    store: &'a mut CarriedConflictStore,
    index: usize,
    snapshot: &'a WorktreeSnapshot,
    write_worktree: bool,
    resolved_bytes: Option<&'a [u8]>,
    mode: Option<i32>,
    triple_hash: Option<&'a str>,
    whole_provenance: &'a str,
    chunk_updates: &'a [resolution_cache::ChunkResolutionUpdate<'a>],
}

/// Unified transactional commit funnel for all carried-conflict completions
/// (`apply_staged`, `run_chunk`, and `resolve_carried_whole_locked`).
/// Order: worktree -> conflicts.json -> resolution-cache.json (under repo lock),
/// rolling back conflicts.json and worktree if any step fails.
fn commit_carried_resolution_with_writer<W>(
    commit: CarriedResolutionCommit<'_>,
    write_store: W,
) -> Result<(), ResolveError>
where
    W: FnOnce(&Path, &CarriedConflictStore) -> Result<(), ResolveError>,
{
    let CarriedResolutionCommit {
        paths,
        repo_root,
        conflict_path,
        relative,
        store,
        index,
        snapshot,
        write_worktree,
        resolved_bytes,
        mode,
        triple_hash,
        whole_provenance,
        chunk_updates,
    } = commit;

    let original_store = store.clone();
    if write_worktree {
        if let Err(error) = merge::materialize_write(repo_root, relative, resolved_bytes, mode) {
            let original = error.to_string();
            return match restore_worktree_snapshot(repo_root, relative, snapshot) {
                Ok(()) => Err(ResolveError::Failed(original)),
                Err(rollback) => Err(ResolveError::Failed(format!(
                    "{original}; worktree rollback failed: {rollback}"
                ))),
            };
        }
    }

    store.conflicts.remove(index);
    if let Err(error) = write_store(conflict_path, store) {
        *store = original_store;
        let original = error.to_string();
        if !write_worktree {
            return Err(ResolveError::Failed(original));
        }
        return match restore_worktree_snapshot(repo_root, relative, snapshot) {
            Ok(()) => Err(ResolveError::Failed(original)),
            Err(rollback) => Err(ResolveError::Failed(format!(
                "{original}; worktree rollback failed: {rollback}"
            ))),
        };
    }

    // Only accepted resolutions are recorded in resolution_cache. If cache
    // persistence fails, restore both conflict_store and worktree so the three
    // artifacts never silently diverge.
    if let Err(error) = resolution_cache::record_whole_and_chunk_resolutions(
        paths,
        triple_hash,
        resolved_bytes,
        mode,
        whole_provenance,
        chunk_updates,
    ) {
        let original = error.to_string();
        let mut rollback_errors = Vec::new();
        *store = original_store.clone();
        if let Err(store_err) =
            conflicts::write_conflict_store_state(conflict_path, &original_store)
        {
            rollback_errors.push(format!("conflict store rollback failed: {store_err}"));
        }
        if write_worktree {
            if let Err(wt_err) = restore_worktree_snapshot(repo_root, relative, snapshot) {
                rollback_errors.push(format!("worktree rollback failed: {wt_err}"));
            }
        }
        if rollback_errors.is_empty() {
            return Err(ResolveError::Failed(original));
        }
        return Err(ResolveError::Failed(format!(
            "{original}; {}",
            rollback_errors.join("; ")
        )));
    }

    Ok(())
}

fn commit_carried_resolution(commit: CarriedResolutionCommit<'_>) -> Result<(), ResolveError> {
    commit_carried_resolution_with_writer(commit, |path, store| {
        conflicts::write_conflict_store_state(path, store)
            .map_err(|error| ResolveError::Failed(error.to_string()))
    })
}

pub fn run_chunk(
    file: &str,
    chunk_id: &str,
    reference: &str,
    requested_root: &Path,
) -> Result<Value, ResolveError> {
    crate::snapshot::assert_native_ownership_before_context(requested_root)
        .map_err(ResolveError::Failed)?;
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let repo_root = repository.info().worktree.as_deref().ok_or_else(|| {
        ResolveError::Failed("chunk resolution requires a non-bare repository".to_owned())
    })?;
    let path = Path::new(file);
    let relative = file.replace('\\', "/");
    if path.is_absolute()
        || relative.is_empty()
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(ResolveError::Invalid(
            "chunk resolution requires a repository-relative file path".to_owned(),
        ));
    }
    if !repo_root.join(".sd").exists() {
        return Err(ResolveError::Failed(
            "chunk resolution requires an adopted Soda workspace".to_owned(),
        ));
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ResolveError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    let context = cli_workspace(requested_root, timestamp)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    run_locked(&context.store.lock_path(), || {
        resolve_carried_chunk_locked(
            &paths,
            &context.worktree,
            repo_root,
            &relative,
            chunk_id,
            reference,
        )
    })
}

fn resolve_carried_chunk_locked(
    paths: &WorkspacePaths,
    worktree: &str,
    repo_root: &Path,
    relative: &str,
    chunk_id: &str,
    reference: &str,
) -> Result<Value, ResolveError> {
    assert_no_carry_journal(paths, worktree)?;
    let conflict_path = paths.conflicts_path(worktree);
    let (mut store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let index = store
        .conflicts
        .iter()
        .position(|conflict| conflict.path == relative);
    let Some(index) = index.filter(|_| existed) else {
        return Err(ResolveError::Invalid(format!(
            "no carried conflict at {relative}"
        )));
    };
    let conflict = &store.conflicts[index];
    let base = decode_carried_side(conflict.base.as_deref())?;
    let ours = decode_carried_side(conflict.ours.as_deref())?;
    let theirs = decode_carried_side(conflict.theirs.as_deref())?;
    let chunks = chunks_of(base.as_deref(), ours.as_deref(), theirs.as_deref())
        .map_err(ResolveError::Failed)?;
    if !chunks
        .chunks
        .iter()
        .any(|chunk| matches!(chunk, ConflictChunk::Conflict { id, .. } if id == chunk_id))
    {
        return Err(ResolveError::Invalid(format!(
            "{relative} has no conflict chunk {chunk_id:?}"
        )));
    }
    let positional = match reference {
        "base" => "base",
        "current" => {
            if conflict.current_ref.is_some() {
                "ours"
            } else {
                ""
            }
        }
        "incoming" => {
            if conflict.other_ref.is_some() {
                "theirs"
            } else {
                ""
            }
        }
        value
            if conflict
                .current_ref
                .as_ref()
                .is_some_and(|side| side.r#ref == value) =>
        {
            "ours"
        }
        value
            if conflict
                .other_ref
                .as_ref()
                .is_some_and(|side| side.r#ref == value) =>
        {
            "theirs"
        }
        _ => "",
    };
    if positional.is_empty() {
        return Err(ResolveError::Invalid(format!(
            "{reference:?} is not a side of the conflict in {relative}"
        )));
    }
    let mut decisions = conflict.decisions.clone().unwrap_or_default();
    decisions.insert(
        chunk_id.to_owned(),
        conflicts::ChunkDecision {
            kind: "take-ref".to_owned(),
            r#ref: positional.to_owned(),
        },
    );
    let projection = chunks
        .project(
            &decisions,
            conflict
                .current_ref
                .as_ref()
                .map(|side| side.r#ref.as_str()),
            conflict.other_ref.as_ref().map(|side| side.r#ref.as_str()),
        )
        .map_err(ResolveError::Invalid)?;
    let mode = conflicts::mode_to_git(
        conflict
            .ours_mode
            .as_deref()
            .or(conflict.theirs_mode.as_deref()),
    )
    .map_err(ResolveError::Failed)?;
    match projection {
        ChunkProjection::Pending(bytes) => {
            store.conflicts[index].decisions = Some(decisions);
            store.conflicts[index].materialized = Some(conflicts::encode_base64(&bytes));
            store.conflicts[index].view_flushed = Some(false);
            conflicts::write_conflict_store_state(&conflict_path, &store)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            merge::materialize_write(repo_root, relative, Some(&bytes), mode)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            store.conflicts[index].view_flushed = Some(true);
            conflicts::write_conflict_store_state(&conflict_path, &store)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
        }
        ChunkProjection::Content(bytes) => {
            let snapshot = capture_worktree_snapshot_on_disk(repo_root, relative)?;
            let triple_hash = conflict.triple_hash.clone();
            let mut chunk_updates = Vec::new();
            for chunk in &chunks.chunks {
                if let ConflictChunk::Conflict {
                    id,
                    base: Some(_),
                    ours: Some(_),
                    theirs: Some(_),
                } = chunk
                {
                    let decision = decisions.get(id).ok_or_else(|| {
                        ResolveError::Failed(format!("missing decided conflict chunk {id}"))
                    })?;
                    chunk_updates.push(resolution_cache::ChunkResolutionUpdate {
                        chunk_id: id.as_str(),
                        r#ref: decision.r#ref.as_str(),
                        provenance: "take-chunk-ref",
                    });
                }
            }
            commit_carried_resolution(CarriedResolutionCommit {
                paths,
                repo_root,
                conflict_path: &conflict_path,
                relative,
                store: &mut store,
                index,
                snapshot: &snapshot,
                write_worktree: true,
                resolved_bytes: Some(&bytes),
                mode,
                triple_hash: triple_hash.as_deref(),
                whole_provenance: "take-chunk-refs",
                chunk_updates: &chunk_updates,
            })?;
        }
        ChunkProjection::Deleted => {
            let snapshot = capture_worktree_snapshot_on_disk(repo_root, relative)?;
            let triple_hash = conflict.triple_hash.clone();
            commit_carried_resolution(CarriedResolutionCommit {
                paths,
                repo_root,
                conflict_path: &conflict_path,
                relative,
                store: &mut store,
                index,
                snapshot: &snapshot,
                write_worktree: true,
                resolved_bytes: None,
                mode: None,
                triple_hash: triple_hash.as_deref(),
                whole_provenance: "take-chunk-refs",
                chunk_updates: &[],
            })?;
        }
    }
    Ok(json!([{"status": "resolved", "path": relative, "chunk": chunk_id, "accepted": reference}]))
}

fn assert_no_carry_journal(paths: &WorkspacePaths, worktree: &str) -> Result<(), ResolveError> {
    if conflicts::read_carry_journal(&paths.carry_journal_path(worktree))
        .map_err(|error| ResolveError::Failed(error.to_string()))?
        .is_some()
    {
        return Err(ResolveError::Failed(
            "cannot resolve while a carry journal is incomplete".to_owned(),
        ));
    }
    Ok(())
}

fn decode_carried_side(encoded: Option<&str>) -> Result<Option<Vec<u8>>, ResolveError> {
    encoded
        .map(|encoded| {
            resolution_cache::decode_base64(encoded).map_err(|error| {
                ResolveError::Invalid(format!("invalid carried conflict side: {error}"))
            })
        })
        .transpose()
}

#[derive(Debug)]
struct WorktreeSnapshot {
    bytes: Option<Vec<u8>>,
    mode: Option<i32>,
}

fn regular_worktree_mode(
    mode: Option<i32>,
    writing_bytes: bool,
    relative: &str,
) -> Result<Option<i32>, ResolveError> {
    if writing_bytes && mode.is_some_and(|mode| !matches!(mode, 0o100644 | 0o100755)) {
        return Err(ResolveError::Invalid(format!(
            "resolution cannot write bytes with unsupported regular-file mode for {relative}"
        )));
    }
    Ok(mode)
}

fn capture_worktree_snapshot(
    repository: &GitRepository,
    repo_root: &Path,
    relative: &str,
) -> Result<WorktreeSnapshot, ResolveError> {
    let path = repo_root.join(relative);
    let bytes = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(ResolveError::Failed(error.to_string())),
    };
    let mode = match repository
        .read_worktree_file_mode(relative)
        .map_err(|error| ResolveError::Failed(error.to_string()))?
    {
        GitFileMode::Regular => Some(0o100644),
        GitFileMode::Executable => Some(0o100755),
        GitFileMode::Symlink => Some(0o120000),
        GitFileMode::Missing => None,
        GitFileMode::Directory => {
            return Err(ResolveError::Invalid(format!(
                "resolve requires a regular worktree file: {relative}"
            )))
        }
    };
    Ok(WorktreeSnapshot { bytes, mode })
}

fn capture_worktree_snapshot_on_disk(
    repo_root: &Path,
    relative: &str,
) -> Result<WorktreeSnapshot, ResolveError> {
    let path = repo_root.join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(ResolveError::Failed(error.to_string())),
    };
    let Some(metadata) = metadata else {
        return Ok(WorktreeSnapshot {
            bytes: None,
            mode: None,
        });
    };
    if metadata.is_dir() {
        return Err(ResolveError::Invalid(format!(
            "resolve requires a regular worktree file: {relative}"
        )));
    }
    let mode = if metadata.file_type().is_symlink() {
        Some(0o120000)
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 != 0 {
                Some(0o100755)
            } else {
                Some(0o100644)
            }
        }
        #[cfg(not(unix))]
        {
            Some(0o100644)
        }
    };
    let bytes = if metadata.file_type().is_symlink() {
        let target =
            fs::read_link(&path).map_err(|error| ResolveError::Failed(error.to_string()))?;
        Some(target.to_string_lossy().into_owned().into_bytes())
    } else {
        Some(fs::read(&path).map_err(|error| ResolveError::Failed(error.to_string()))?)
    };
    Ok(WorktreeSnapshot { bytes, mode })
}

fn restore_worktree_snapshot(
    repo_root: &Path,
    relative: &str,
    snapshot: &WorktreeSnapshot,
) -> Result<(), ResolveError> {
    merge::materialize_write(
        repo_root,
        relative,
        snapshot.bytes.as_deref(),
        snapshot.mode,
    )
    .map_err(|error| ResolveError::Failed(error.to_string()))
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, ResolveError> {
    crate::snapshot::assert_native_ownership_before_context(requested_root)
        .map_err(ResolveError::Failed)?;
    let request = parse_request(args)?;
    if let Choice::Chunk { id, reference } = &request.choice {
        return run_chunk(&request.file, id, reference, requested_root);
    }
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let repo_root =
        repository.info().worktree.as_deref().ok_or_else(|| {
            ResolveError::Failed("resolve requires a non-bare repository".to_owned())
        })?;
    let relative = if Path::new(&request.file).is_absolute() {
        rel_repo_path(Path::new(&request.file), repo_root)
    } else {
        request.file.replace('\\', "/")
    };
    if relative.is_empty() || relative == "." || relative.starts_with("../") {
        return Err(ResolveError::Invalid(
            "resolve requires a repository-relative file path".to_owned(),
        ));
    }

    let workspace_root = repo_root.join(".sd");
    if workspace_root.exists() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ResolveError::Failed("system clock is before Unix epoch".to_owned()))?
            .as_millis()
            .to_string();
        let context = cli_workspace(requested_root, timestamp)
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let conflict_path = paths.conflicts_path(&context.worktree);
        let lock_path = context.store.lock_path();
        return run_locked(&lock_path, || {
            assert_no_carry_journal(&paths, &context.worktree)?;
            let (store, existed) = conflicts::read_conflict_store(&conflict_path)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            resolve_locked(
                ResolveExecution {
                    repository: &repository,
                    repo_root,
                    request: &request,
                    relative: &relative,
                    conflict_path: Some(&conflict_path),
                    cache_paths: Some(&paths),
                    worktree: Some(&context.worktree),
                },
                store,
                existed,
            )
        });
    }

    resolve_locked(
        ResolveExecution {
            repository: &repository,
            repo_root,
            request: &request,
            relative: &relative,
            conflict_path: None,
            cache_paths: None,
            worktree: None,
        },
        CarriedConflictStore {
            version: conflicts::CONFLICTS_VERSION,
            conflicts: Vec::new(),
            extra: std::collections::BTreeMap::new(),
        },
        false,
    )
}

fn run_locked<T, F>(lock_path: &Path, operation: F) -> Result<T, ResolveError>
where
    F: FnOnce() -> Result<T, ResolveError>,
{
    match locks::run_guarded(lock_path, locks::LockOptions::default(), operation) {
        Ok(value) => Ok(value),
        Err(GuardedError::Operation(error)) => Err(error),
        Err(error) => Err(ResolveError::Failed(error.to_string())),
    }
}

struct ResolveExecution<'a> {
    repository: &'a GitRepository,
    repo_root: &'a Path,
    request: &'a ResolveRequest,
    relative: &'a str,
    conflict_path: Option<&'a Path>,
    cache_paths: Option<&'a WorkspacePaths>,
    worktree: Option<&'a str>,
}

fn resolve_locked(
    execution: ResolveExecution<'_>,
    mut store: CarriedConflictStore,
    existed: bool,
) -> Result<Value, ResolveError> {
    let ResolveExecution {
        repository,
        repo_root,
        request,
        relative,
        conflict_path,
        cache_paths,
        worktree,
    } = execution;
    let record = store
        .conflicts
        .iter()
        .find(|conflict| conflict.path == relative)
        .cloned();
    if let (Some(record), Some(path), Some(paths), Some(worktree)) =
        (record.as_ref(), conflict_path, cache_paths, worktree)
    {
        let index = store
            .conflicts
            .iter()
            .position(|conflict| conflict.path == relative)
            .ok_or_else(|| {
                ResolveError::Failed(format!(
                    "carried conflict at {relative} disappeared before resolution"
                ))
            })?;
        return resolve_carried_whole_locked(
            ResolveExecution {
                repository,
                repo_root,
                request,
                relative,
                conflict_path: Some(path),
                cache_paths: Some(paths),
                worktree: Some(worktree),
            },
            &mut store,
            index,
            record,
        );
    }

    let entries = repository
        .list_index_entries()
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let unresolved = entries
        .iter()
        .any(|entry| entry.path == relative && (1..=3).contains(&entry.stage));
    if !unresolved {
        if let (Choice::Worktree, Some(paths), Some(worktree)) =
            (&request.choice, cache_paths, worktree)
        {
            if merge::accept_dependent_resolution(repository, paths, worktree, relative, &store)
                .map_err(|error| ResolveError::Failed(error.to_string()))?
            {
                return Ok(json!([{
                    "status": "resolved",
                    "path": relative,
                    "accepted": "worktree",
                }]));
            }
        }
        return Err(ResolveError::Failed(format!(
            "no unresolved index conflict at {relative}"
        )));
    }

    let (accepted, resolved_bytes, resolved_mode) = match &request.choice {
        Choice::Worktree => {
            let bytes = repository
                .read_worktree_bytes(relative)
                .map_err(|error| ResolveError::Failed(error.to_string()))?
                .ok_or_else(|| {
                    ResolveError::Failed(format!(
                        "cannot resolve missing worktree file {relative} without a delete choice"
                    ))
                })?;
            if conflicts::contains_conflict_marker(&bytes) {
                return Err(ResolveError::Failed(format!(
                    "conflict markers remain in {relative}; edit them before resolving"
                )));
            }
            let mode = mode_from_worktree(repository, relative)?;
            repository
                .add_worktree_path(relative, mode)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            ("worktree".to_owned(), Some(bytes), Some(mode))
        }
        Choice::Current | Choice::Incoming | Choice::Base | Choice::Reference(_) => {
            let stage = selected_stage(&request.choice, record.as_ref());
            if stage == 0 {
                return Err(ResolveError::Invalid(format!(
                    "reference is not a side of conflict {relative}"
                )));
            }
            let selected = entries
                .iter()
                .find(|entry| entry.path == relative && entry.stage == stage);
            let snapshot = capture_worktree_snapshot(repository, repo_root, relative)?;
            match selected {
                Some(entry) => {
                    let bytes = repository
                        .read_blob(entry.oid)
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
                    let path = repo_root.join(relative);
                    write_resolved_file(&path, &bytes, entry.mode)?;
                    if let Err(error) =
                        repository.add_cacheinfo(entry.mode, entry.oid, PathBuf::from(relative))
                    {
                        let original = error.to_string();
                        return match restore_worktree_snapshot(repo_root, relative, &snapshot) {
                            Ok(()) => Err(ResolveError::Failed(original)),
                            Err(rollback) => Err(ResolveError::Failed(format!(
                                "{original}; worktree rollback failed: {rollback}"
                            ))),
                        };
                    }
                    (
                        choice_name(&request.choice, record.as_ref()),
                        Some(bytes),
                        Some(entry.mode),
                    )
                }
                None => {
                    let path = repo_root.join(relative);
                    remove_resolved_file(&path)?;
                    if let Err(error) = repository.remove_path(PathBuf::from(relative)) {
                        let original = error.to_string();
                        return match restore_worktree_snapshot(repo_root, relative, &snapshot) {
                            Ok(()) => Err(ResolveError::Failed(original)),
                            Err(rollback) => Err(ResolveError::Failed(format!(
                                "{original}; worktree rollback failed: {rollback}"
                            ))),
                        };
                    }
                    (choice_name(&request.choice, record.as_ref()), None, None)
                }
            }
        }
        Choice::Chunk { .. } => {
            return Err(ResolveError::Invalid(
                "chunk resolution must use the carried-conflict path".to_owned(),
            ))
        }
    };

    if let Some(paths) = cache_paths {
        let provenance = if accepted == "worktree" {
            accepted.clone()
        } else {
            format!("take-ref:{accepted}")
        };
        resolution_cache::record_whole_file_resolution(
            paths,
            record
                .as_ref()
                .and_then(|conflict| conflict.triple_hash.as_deref()),
            resolved_bytes.as_deref(),
            resolved_mode,
            &provenance,
        )
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }

    if existed {
        store.conflicts.retain(|conflict| conflict.path != relative);
        conflicts::write_conflict_store_state(
            conflict_path.ok_or_else(|| {
                ResolveError::Failed("conflict sidecar path is unavailable".to_owned())
            })?,
            &store,
        )
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }

    let remaining_stages = repository
        .list_index_entries()
        .map_err(|error| ResolveError::Failed(error.to_string()))?
        .into_iter()
        .any(|entry| entry.path == relative && (1..=3).contains(&entry.stage));
    if remaining_stages {
        return Err(ResolveError::Failed(format!(
            "could not clear unresolved index stages for {relative}"
        )));
    }

    Ok(json!([{
        "status": "resolved",
        "path": relative,
        "accepted": accepted,
    }]))
}

fn resolve_carried_whole_locked(
    execution: ResolveExecution<'_>,
    store: &mut CarriedConflictStore,
    index: usize,
    record: &CarriedConflict,
) -> Result<Value, ResolveError> {
    let ResolveExecution {
        repository,
        repo_root,
        request,
        relative,
        conflict_path: Some(conflict_path),
        cache_paths: Some(paths),
        worktree: Some(worktree),
    } = execution
    else {
        return Err(ResolveError::Failed(
            "carried conflict has no workspace context".to_owned(),
        ));
    };
    assert_no_carry_journal(paths, worktree)?;
    let selected = match &request.choice {
        Choice::Worktree => None,
        Choice::Current => record.current_ref.as_ref().map(|side| {
            (
                side.r#ref.as_str(),
                record.ours.as_deref(),
                record.ours_mode.as_deref(),
            )
        }),
        Choice::Incoming => record.other_ref.as_ref().map(|side| {
            (
                side.r#ref.as_str(),
                record.theirs.as_deref(),
                record.theirs_mode.as_deref(),
            )
        }),
        Choice::Base => Some(("base", record.base.as_deref(), record.base_mode.as_deref())),
        Choice::Reference(reference) if reference == "base" => {
            Some(("base", record.base.as_deref(), record.base_mode.as_deref()))
        }
        Choice::Reference(reference)
            if record
                .current_ref
                .as_ref()
                .is_some_and(|side| side.r#ref == *reference) =>
        {
            record.current_ref.as_ref().map(|side| {
                (
                    side.r#ref.as_str(),
                    record.ours.as_deref(),
                    record.ours_mode.as_deref(),
                )
            })
        }
        Choice::Reference(reference)
            if record
                .other_ref
                .as_ref()
                .is_some_and(|side| side.r#ref == *reference) =>
        {
            record.other_ref.as_ref().map(|side| {
                (
                    side.r#ref.as_str(),
                    record.theirs.as_deref(),
                    record.theirs_mode.as_deref(),
                )
            })
        }
        Choice::Reference(reference) => {
            return Err(ResolveError::Invalid(format!(
                "{reference:?} is not a side of the conflict in {relative}"
            )));
        }
        Choice::Chunk { .. } => {
            return Err(ResolveError::Invalid(
                "chunk resolution must use the carried-conflict path".to_owned(),
            ));
        }
    };
    let selected = selected
        .map(|(accepted, encoded, mode)| {
            let mode = conflicts::mode_to_git(mode).map_err(ResolveError::Failed)?;
            decode_carried_side(encoded).map(|bytes| (accepted.to_owned(), bytes, mode))
        })
        .transpose()?;
    if record.view_flushed == Some(false) {
        let materialized = record.materialized.as_deref().ok_or_else(|| {
            ResolveError::Failed(format!(
                "unflushed conflict {relative} has no materialized view"
            ))
        })?;
        let markers = resolution_cache::decode_base64(materialized).map_err(|error| {
            ResolveError::Failed(format!("invalid materialized conflict {relative}: {error}"))
        })?;
        let live = fs::read(repo_root.join(relative));
        match live {
            Ok(ref bytes) if conflicts::contains_conflict_marker(bytes) => {}
            Ok(_) => merge::materialize_write(
                repo_root,
                relative,
                Some(&markers),
                conflicts::mode_to_git(
                    record
                        .ours_mode
                        .as_deref()
                        .or(record.theirs_mode.as_deref()),
                )
                .map_err(ResolveError::Failed)?,
            )
            .map_err(|error| ResolveError::Failed(error.to_string()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => merge::materialize_write(
                repo_root,
                relative,
                Some(&markers),
                conflicts::mode_to_git(
                    record
                        .ours_mode
                        .as_deref()
                        .or(record.theirs_mode.as_deref()),
                )
                .map_err(ResolveError::Failed)?,
            )
            .map_err(|error| ResolveError::Failed(error.to_string()))?,
            Err(error) => return Err(ResolveError::Failed(error.to_string())),
        }
        store.conflicts[index].view_flushed = Some(true);
        conflicts::write_conflict_store_state(conflict_path, store)
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }

    let snapshot = capture_worktree_snapshot(repository, repo_root, relative)?;
    let (accepted, resolved, mode, write_worktree) = match selected {
        Some((accepted, bytes, mode)) => (accepted, bytes, mode, true),
        None => {
            let bytes = match fs::read(repo_root.join(relative)) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(ResolveError::Failed(error.to_string())),
            };
            if bytes
                .as_deref()
                .is_some_and(conflicts::contains_conflict_marker)
            {
                return Err(ResolveError::Failed(format!(
                    "conflict markers remain in {relative}"
                )));
            }
            let mode = if bytes.is_some() {
                Some(mode_from_worktree(repository, relative)?)
            } else {
                None
            };
            ("worktree".to_owned(), bytes, mode, false)
        }
    };
    let provenance = if accepted == "worktree" {
        "worktree".to_owned()
    } else {
        format!("take-ref:{accepted}")
    };
    commit_carried_resolution(CarriedResolutionCommit {
        paths,
        repo_root,
        conflict_path,
        relative,
        store,
        index,
        snapshot: &snapshot,
        write_worktree,
        resolved_bytes: resolved.as_deref(),
        mode,
        triple_hash: record.triple_hash.as_deref(),
        whole_provenance: &provenance,
        chunk_updates: &[],
    })?;
    Ok(json!([{"status": "resolved", "path": relative}]))
}

#[derive(Debug)]
struct ResolveRequest {
    file: String,
    choice: Choice,
}

#[derive(Debug)]
enum Choice {
    Worktree,
    Current,
    Incoming,
    Base,
    Reference(String),
    Chunk { id: String, reference: String },
}

fn parse_request(args: &[String]) -> Result<ResolveRequest, ResolveError> {
    let usage = "usage: resolve <file> [-u|-i|-b|-a <ref>] [-c <chunk>]";
    let Some(file) = args.first() else {
        return Err(ResolveError::Invalid(usage.to_owned()));
    };
    let choice = match args {
        [_] => Choice::Worktree,
        [_, flag] => match flag.as_str() {
            "-u" => Choice::Current,
            "-i" => Choice::Incoming,
            "-b" => Choice::Base,
            _ => return Err(ResolveError::Invalid(usage.to_owned())),
        },
        [_, flag, value] if flag == "-a" && !value.trim().is_empty() => {
            Choice::Reference(value.clone())
        }
        [_, chunk_flag, id, accept_flag, reference]
            if chunk_flag == "-c"
                && accept_flag == "-a"
                && !id.trim().is_empty()
                && !reference.trim().is_empty() =>
        {
            Choice::Chunk {
                id: id.clone(),
                reference: reference.clone(),
            }
        }
        [_, accept_flag, reference, chunk_flag, id]
            if accept_flag == "-a"
                && chunk_flag == "-c"
                && !id.trim().is_empty()
                && !reference.trim().is_empty() =>
        {
            Choice::Chunk {
                id: id.clone(),
                reference: reference.clone(),
            }
        }
        [_, chunk_flag, id, role] if chunk_flag == "-c" && !id.trim().is_empty() => Choice::Chunk {
            id: id.clone(),
            reference: role_reference(role)
                .ok_or_else(|| ResolveError::Invalid(usage.to_owned()))?
                .to_owned(),
        },
        [_, role, chunk_flag, id] if chunk_flag == "-c" && !id.trim().is_empty() => Choice::Chunk {
            id: id.clone(),
            reference: role_reference(role)
                .ok_or_else(|| ResolveError::Invalid(usage.to_owned()))?
                .to_owned(),
        },
        _ => return Err(ResolveError::Invalid(usage.to_owned())),
    };
    Ok(ResolveRequest {
        file: file.clone(),
        choice,
    })
}

fn role_reference(flag: &str) -> Option<&'static str> {
    match flag {
        "-u" => Some("current"),
        "-i" => Some("incoming"),
        "-b" => Some("base"),
        _ => None,
    }
}

fn choice_name(choice: &Choice, record: Option<&CarriedConflict>) -> String {
    match choice {
        Choice::Current => "current".to_owned(),
        Choice::Incoming => "incoming".to_owned(),
        Choice::Base => "base".to_owned(),
        Choice::Reference(reference) => record
            .and_then(|value| value.current_ref.as_ref())
            .filter(|side| side.r#ref == reference.as_str())
            .map(|side| side.r#ref.clone())
            .or_else(|| {
                record
                    .and_then(|value| value.other_ref.as_ref())
                    .filter(|side| side.r#ref == reference.as_str())
                    .map(|side| side.r#ref.clone())
            })
            .unwrap_or_else(|| reference.clone()),
        Choice::Worktree => "worktree".to_owned(),
        Choice::Chunk { .. } => "chunk".to_owned(),
    }
}

fn selected_stage(choice: &Choice, record: Option<&CarriedConflict>) -> i32 {
    match choice {
        Choice::Current => 2,
        Choice::Incoming => 3,
        Choice::Base => 1,
        Choice::Reference(reference) => {
            if record
                .and_then(|value| value.current_ref.as_ref())
                .is_some_and(|side| side.r#ref == reference.as_str())
            {
                2
            } else if record
                .and_then(|value| value.other_ref.as_ref())
                .is_some_and(|side| side.r#ref == reference.as_str())
            {
                3
            } else {
                0
            }
        }
        Choice::Worktree => 0,
        Choice::Chunk { .. } => 0,
    }
}

fn mode_from_worktree(repository: &GitRepository, path: &str) -> Result<i32, ResolveError> {
    match repository
        .read_worktree_file_mode(path)
        .map_err(|error| ResolveError::Failed(error.to_string()))?
    {
        GitFileMode::Regular => Ok(0o100644),
        GitFileMode::Executable => Ok(0o100755),
        GitFileMode::Symlink => Ok(0o120000),
        GitFileMode::Directory | GitFileMode::Missing => Err(ResolveError::Failed(format!(
            "resolve requires a regular worktree file: {path}"
        ))),
    }
}

fn write_resolved_file(path: &Path, bytes: &[u8], mode: i32) -> Result<(), ResolveError> {
    #[cfg(not(unix))]
    let _ = mode;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| ResolveError::Failed(format!("could not create parent: {error}")))?;
    }
    fs::write(path, bytes)
        .map_err(|error| ResolveError::Failed(format!("could not write resolved file: {error}")))?;
    #[cfg(unix)]
    if mode == 0o100755 {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)
            .map_err(|error| ResolveError::Failed(error.to_string()))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions)
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }
    Ok(())
}

fn remove_resolved_file(path: &Path) -> Result<(), ResolveError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
    .map_err(|error| ResolveError::Failed(format!("could not remove resolved file: {error}")))
}

#[cfg(test)]
mod chunk_tests;
