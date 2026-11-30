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

type StoredSelection = (String, Option<Vec<u8>>, Option<i32>);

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
    let snapshot = capture_legacy_worktree_snapshot(&repository, repo_root, relative)?;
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
    mut write_store: F,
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

    let snapshot = capture_legacy_worktree_snapshot(repository, repo_root, relative)?;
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

    let original_store = store.clone();
    if let Err(error) =
        merge::materialize_write(repo_root, relative, input.resolved_bytes.as_deref(), mode)
    {
        let original = error.to_string();
        return match restore_legacy_worktree_snapshot(repo_root, relative, &snapshot) {
            Ok(()) => Err(ResolveError::Failed(original)),
            Err(rollback) => Err(ResolveError::Failed(format!(
                "{original}; worktree rollback failed: {rollback}"
            ))),
        };
    }

    store.conflicts.remove(index);
    if let Err(error) = write_store(&conflict_path, &store) {
        let original = error.to_string();
        return match restore_legacy_worktree_snapshot(repo_root, relative, &snapshot) {
            Ok(()) => Err(ResolveError::Failed(original)),
            Err(rollback) => Err(ResolveError::Failed(format!(
                "{original}; worktree rollback failed: {rollback}"
            ))),
        };
    }

    // Only accepted Apply results are recorded in resolution_cache. If cache
    // persistence fails, restore both conflict_store and worktree so the three
    // artifacts never silently diverge.
    if let Err(error) = resolution_cache::record_whole_file_resolution(
        paths,
        record.triple_hash.as_deref(),
        input.resolved_bytes.as_deref(),
        mode,
        provenance,
    ) {
        let original = error.to_string();
        let mut rollback_errors = Vec::new();
        if let Err(store_err) =
            conflicts::write_conflict_store_state(&conflict_path, &original_store)
        {
            rollback_errors.push(format!("conflict store rollback failed: {store_err}"));
        }
        if let Err(wt_err) = restore_legacy_worktree_snapshot(repo_root, relative, &snapshot) {
            rollback_errors.push(format!("worktree rollback failed: {wt_err}"));
        }
        if rollback_errors.is_empty() {
            return Err(ResolveError::Failed(original));
        }
        return Err(ResolveError::Failed(format!(
            "{original}; {}",
            rollback_errors.join("; ")
        )));
    }

    Ok(json!([{
        "status": "resolved",
        "path": relative,
        "accepted": provenance,
        "chunks": expected_set.len(),
    }]))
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
            merge::materialize_write(repo_root, relative, Some(&bytes), mode)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            resolution_cache::record_whole_file_resolution(
                paths,
                conflict.triple_hash.as_deref(),
                Some(&bytes),
                mode,
                "take-chunk-refs",
            )
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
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
                    resolution_cache::record_chunk_resolution(
                        paths,
                        Some(id),
                        &decision.r#ref,
                        "take-chunk-ref",
                    )
                    .map_err(|error| ResolveError::Failed(error.to_string()))?;
                }
            }
            store.conflicts.remove(index);
            conflicts::write_conflict_store_state(&conflict_path, &store)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
        }
        ChunkProjection::Deleted => {
            merge::materialize_write(repo_root, relative, None, None)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            resolution_cache::record_whole_file_resolution(
                paths,
                conflict.triple_hash.as_deref(),
                None,
                None,
                "take-chunk-refs",
            )
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
            store.conflicts.remove(index);
            conflicts::write_conflict_store_state(&conflict_path, &store)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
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
struct LegacyWorktreeSnapshot {
    bytes: Option<Vec<u8>>,
    mode: Option<i32>,
}

fn resolve_legacy_carried_whole_locked(
    repository: &GitRepository,
    repo_root: &Path,
    request: &ResolveRequest,
    relative: &str,
    conflict_path: &Path,
    target: conflicts::LegacyConflictTarget,
) -> Result<Value, ResolveError> {
    let selection = &target.selection;
    if selection.path.replace('\\', "/") != relative {
        return Err(ResolveError::Invalid(format!(
            "legacy conflict path does not match {relative}"
        )));
    }
    let base = decode_carried_side(selection.base.as_deref())?;
    let ours = decode_carried_side(selection.ours.as_deref())?;
    let theirs = decode_carried_side(selection.theirs.as_deref())?;
    let _materialized = decode_carried_side(selection.materialized.as_deref())?;
    let _marker_bytes = decode_carried_side(selection.marker_bytes.as_deref())?;
    let mut updated_store = target.raw_store.clone();
    let records = updated_store
        .get_mut("conflicts")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            ResolveError::Failed("legacy conflict store conflicts is not an array".to_owned())
        })?;
    if target.target_index >= records.len() {
        return Err(ResolveError::Failed(
            "legacy conflict target index changed before store write".to_owned(),
        ));
    }
    records.remove(target.target_index);

    if selection.known_placeholder && !matches!(&request.choice, Choice::Worktree) {
        return Err(ResolveError::Invalid(
            "legacy placeholder conflicts support only worktree resolution".to_owned(),
        ));
    }

    let (accepted, resolved, resolved_mode) = match &request.choice {
        Choice::Worktree => {
            if selection.view_flushed == Some(false) {
                return Err(ResolveError::Invalid(format!(
                    "legacy conflict {relative} has an unflushed view; edit the worktree after it is flushed"
                )));
            }
            let snapshot = capture_legacy_worktree_snapshot(repository, repo_root, relative)?;
            if snapshot
                .bytes
                .as_deref()
                .is_some_and(conflicts::contains_conflict_marker)
            {
                return Err(ResolveError::Invalid(format!(
                    "conflict markers remain in {relative}"
                )));
            }
            let mode = regular_worktree_mode(snapshot.mode, snapshot.bytes.is_some(), relative)?;
            ("worktree".to_owned(), snapshot.bytes, mode)
        }
        Choice::Current => legacy_stored_selection(
            selection.current_ref.as_deref(),
            ours,
            selection.ours_mode,
            "current",
            relative,
        )?,
        Choice::Incoming => legacy_stored_selection(
            selection.other_ref.as_deref(),
            theirs,
            selection.theirs_mode,
            "incoming",
            relative,
        )?,
        Choice::Base => {
            legacy_stored_selection(Some("base"), base, selection.base_mode, "base", relative)?
        }
        Choice::Reference(reference) if reference == "base" => {
            legacy_stored_selection(Some("base"), base, selection.base_mode, "base", relative)?
        }
        Choice::Reference(reference) if selection.current_ref.as_deref() == Some(reference) => {
            legacy_stored_selection(
                Some(reference),
                ours,
                selection.ours_mode,
                reference,
                relative,
            )?
        }
        Choice::Reference(reference) if selection.other_ref.as_deref() == Some(reference) => {
            legacy_stored_selection(
                Some(reference),
                theirs,
                selection.theirs_mode,
                reference,
                relative,
            )?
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

    let snapshot = capture_legacy_worktree_snapshot(repository, repo_root, relative)?;
    if snapshot
        .mode
        .is_some_and(|mode| !matches!(mode, 0o100644 | 0o100755))
    {
        return Err(ResolveError::Invalid(format!(
            "legacy resolution requires a regular worktree file: {relative}"
        )));
    }
    if resolved.is_some() && snapshot.mode.is_none() && resolved_mode.is_none() {
        return Err(ResolveError::Invalid(format!(
            "legacy resolution cannot create {relative} without a stored mode"
        )));
    }
    merge::materialize_write(repo_root, relative, resolved.as_deref(), resolved_mode)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;

    if let Err(error) = crate::sidecar::write_json_atomic(conflict_path, &updated_store) {
        let original = error.to_string();
        return match restore_legacy_worktree_snapshot(repo_root, relative, &snapshot) {
            Ok(()) => Err(ResolveError::Failed(original)),
            Err(rollback) => Err(ResolveError::Failed(format!(
                "{original}; rollback failed: {rollback}"
            ))),
        };
    }

    Ok(json!([{
        "status": "resolved",
        "path": relative,
        "accepted": accepted,
    }]))
}

fn legacy_stored_selection(
    identity: Option<&str>,
    bytes: Option<Vec<u8>>,
    mode: Option<i32>,
    accepted: &str,
    relative: &str,
) -> Result<StoredSelection, ResolveError> {
    let Some(identity) = identity else {
        return Err(ResolveError::Invalid(format!(
            "{accepted:?} is not a stored side of the conflict in {relative}"
        )));
    };
    regular_worktree_mode(mode, bytes.is_some(), relative)?;
    Ok((identity.to_owned(), bytes, mode))
}

fn regular_worktree_mode(
    mode: Option<i32>,
    writing_bytes: bool,
    relative: &str,
) -> Result<Option<i32>, ResolveError> {
    if writing_bytes && mode.is_some_and(|mode| !matches!(mode, 0o100644 | 0o100755)) {
        return Err(ResolveError::Invalid(format!(
            "legacy resolution cannot write bytes with unsupported regular-file mode for {relative}"
        )));
    }
    Ok(mode)
}

fn capture_legacy_worktree_snapshot(
    repository: &GitRepository,
    repo_root: &Path,
    relative: &str,
) -> Result<LegacyWorktreeSnapshot, ResolveError> {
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
    Ok(LegacyWorktreeSnapshot { bytes, mode })
}

fn restore_legacy_worktree_snapshot(
    repo_root: &Path,
    relative: &str,
    snapshot: &LegacyWorktreeSnapshot,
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
            if let Some(legacy_target) =
                conflicts::read_legacy_conflict_target(&conflict_path, &relative)
                    .map_err(|error| ResolveError::Failed(error.to_string()))?
            {
                return resolve_legacy_carried_whole_locked(
                    &repository,
                    repo_root,
                    &request,
                    &relative,
                    &conflict_path,
                    legacy_target,
                );
            }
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
            match selected {
                Some(entry) => {
                    let bytes = repository
                        .read_blob(entry.oid)
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
                    let path = repo_root.join(relative);
                    write_resolved_file(&path, &bytes, entry.mode)?;
                    repository
                        .add_cacheinfo(entry.mode, entry.oid, PathBuf::from(&relative))
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
                    (
                        choice_name(&request.choice, record.as_ref()),
                        Some(bytes),
                        Some(entry.mode),
                    )
                }
                None => {
                    let path = repo_root.join(relative);
                    remove_resolved_file(&path)?;
                    repository
                        .remove_path(PathBuf::from(&relative))
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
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

    let (accepted, resolved, mode) = match selected {
        Some((accepted, bytes, mode)) => {
            merge::materialize_write(repo_root, relative, bytes.as_deref(), mode)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            (accepted, bytes, mode)
        }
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
            ("worktree".to_owned(), bytes, mode)
        }
    };
    let provenance = if accepted == "worktree" {
        "worktree".to_owned()
    } else {
        format!("take-ref:{accepted}")
    };
    resolution_cache::record_whole_file_resolution(
        paths,
        record.triple_hash.as_deref(),
        resolved.as_deref(),
        mode,
        &provenance,
    )
    .map_err(|error| ResolveError::Failed(error.to_string()))?;
    store.conflicts.remove(index);
    conflicts::write_conflict_store_state(conflict_path, store)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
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
mod chunk_tests {
    use super::*;
    use crate::conflicts::{self, CarriedConflict};

    trait TestValue {
        type Output;

        fn test_value(self, context: &str) -> Self::Output;
    }

    impl<T, E: std::fmt::Debug> TestValue for Result<T, E> {
        type Output = T;

        fn test_value(self, context: &str) -> Self::Output {
            match self {
                Ok(value) => value,
                Err(error) => panic!("{context}: {error:?}"),
            }
        }
    }

    impl<T> TestValue for Option<T> {
        type Output = T;

        fn test_value(self, context: &str) -> Self::Output {
            match self {
                Some(value) => value,
                None => panic!("{context}"),
            }
        }
    }

    struct TempRoot(PathBuf);

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn conflict_marker_scan_requires_marker_lines() {
        assert!(!conflicts::contains_conflict_marker(
            b"let marker = b\"<<<<<<< current\\n\";\n"
        ));
        assert!(!conflicts::contains_conflict_marker(
            b"marker.extend_from_slice(b\">>>>>>> incoming\\n\");\n"
        ));
        assert!(conflicts::contains_conflict_marker(
            b"<<<<<<< current\nline\n=======\nother\n>>>>>>> incoming\n"
        ));
    }

    #[test]
    fn chunk_cli_request_names_a_chunk_and_ref_identity() {
        let args = ["tracked.txt", "-c", "chunk-id", "-a", "refs/heads/main"].map(str::to_owned);
        let request = parse_request(&args).test_value("valid chunk request");
        assert_eq!(request.file, "tracked.txt");
        match request.choice {
            Choice::Chunk { id, reference } => {
                assert_eq!(id, "chunk-id");
                assert_eq!(reference, "refs/heads/main");
            }
            _ => panic!("expected chunk choice"),
        }
        for args in [
            ["tracked.txt", "-c", "chunk-id", "-u"],
            ["tracked.txt", "-u", "-c", "chunk-id"],
        ] {
            let args = args.map(str::to_owned);
            let request = parse_request(&args).test_value("role flag and chunk are valid");
            assert!(matches!(
                request.choice,
                Choice::Chunk { id, reference } if id == "chunk-id" && reference == "current"
            ));
        }
    }

    #[test]
    fn chunk_resolution_guards_invalid_requests_and_persists_partial_then_final() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-review-chunk-resolution-{unique}"));
        let _cleanup = TempRoot(root.clone());
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let conflict = CarriedConflict {
            path: "tracked.txt".to_owned(),
            current_ref: Some(conflicts::SideRef {
                r#ref: "refs/heads/main".to_owned(),
                name: "main".to_owned(),
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: true,
                commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                extra: std::collections::BTreeMap::new(),
            }),
            other_ref: Some(conflicts::SideRef {
                r#ref: "refs/heads/topic".to_owned(),
                name: "topic".to_owned(),
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: false,
                commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
                extra: std::collections::BTreeMap::new(),
            }),
            cls: vec!["default".to_owned()],
            base: Some(conflicts::encode_base64(b"top\nORIG\nmid\nORIG2\nbot\n")),
            ours: Some(conflicts::encode_base64(b"top\nAAA\nmid\nXXX\nbot\n")),
            theirs: Some(conflicts::encode_base64(b"top\nBBB\nmid\nYYY\nbot\n")),
            base_mode: Some("100644".to_owned()),
            ours_mode: Some("100644".to_owned()),
            theirs_mode: Some("100644".to_owned()),
            materialized: None,
            view_flushed: None,
            created_at: "2026-09-29T00:00:00.000Z".to_owned(),
            origin: Some("carry".to_owned()),
            triple_hash: Some("test-triple".to_owned()),
            decisions: None,
            extra: std::collections::BTreeMap::new(),
        };
        conflicts::write_conflict_store(&conflict_path, vec![conflict])
            .test_value("write conflict store fixture");
        let file = root.join("tracked.txt");
        fs::write(&file, b"original view\n").test_value("write original worktree view");
        let original_record = fs::read(&conflict_path).test_value("read original conflict store");
        let first = "2aa5a044316fef5200fea83f8712c2fd358fef2d";
        let second = "60b29b5dd7f80b16c4211c8ea70fddfaa575d105";
        fs::write(
            paths.carry_journal_path("main"),
            serde_json::to_vec(&json!({"version": 1, "files": []}))
                .test_value("serialize incomplete carry journal fixture"),
        )
        .test_value("write incomplete carry journal fixture");
        let blocked = resolve_carried_chunk_locked(
            &paths,
            "main",
            &root,
            "tracked.txt",
            first,
            "refs/heads/main",
        )
        .expect_err("incomplete carry must block resolution");
        assert!(blocked.to_string().contains("carry journal"));
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged conflict store"),
            original_record
        );
        assert_eq!(
            fs::read(&file).test_value("read unchanged worktree view"),
            b"original view\n"
        );
        fs::remove_file(paths.carry_journal_path("main"))
            .test_value("remove incomplete carry journal fixture");
        assert!(resolve_carried_chunk_locked(
            &paths,
            "main",
            &root,
            "tracked.txt",
            "missing",
            "refs/heads/main"
        )
        .is_err());
        assert!(resolve_carried_chunk_locked(
            &paths,
            "main",
            &root,
            "tracked.txt",
            first,
            "not-a-ref"
        )
        .is_err());
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged conflict store"),
            original_record
        );
        assert_eq!(
            fs::read(&file).test_value("read unchanged worktree view"),
            b"original view\n"
        );

        fs::remove_file(&file).test_value("remove worktree view fixture");
        fs::create_dir(&file).test_value("create blocking directory fixture");
        let failure = resolve_carried_chunk_locked(
            &paths,
            "main",
            &root,
            "tracked.txt",
            first,
            "refs/heads/main",
        )
        .expect_err("directory must block marker materialization");
        assert!(failure.to_string().contains("merge path is a directory"));
        let (unflushed, _) = conflicts::read_conflict_store(&conflict_path)
            .test_value("read unflushed conflict store");
        assert_eq!(unflushed.conflicts[0].view_flushed, Some(false));
        assert_eq!(
            unflushed.conflicts[0]
                .decisions
                .as_ref()
                .test_value("partial chunk decision exists")
                .len(),
            1
        );
        fs::remove_dir(&file).test_value("remove blocking directory fixture");

        let partial_result = resolve_carried_chunk_locked(
            &paths,
            "main",
            &root,
            "tracked.txt",
            first,
            "refs/heads/main",
        )
        .test_value("resolve first conflict chunk");
        assert_eq!(
            partial_result,
            json!([{
                "status": "resolved",
                "path": "tracked.txt",
                "chunk": first,
                "accepted": "refs/heads/main"
            }])
        );
        assert_eq!(
            fs::read(&file).test_value("read partially resolved worktree"),
            b"top\nAAA\nmid\n<<<<<<< refs/heads/main\nXXX\n=======\nYYY\n>>>>>>> refs/heads/topic\nbot\n"
        );
        let (partial, _) = conflicts::read_conflict_store(&conflict_path)
            .test_value("read partially resolved conflict store");
        assert_eq!(partial.conflicts[0].view_flushed, Some(true));
        assert_eq!(
            partial.conflicts[0].materialized.as_deref(),
            Some(
                conflicts::encode_base64(
                    &fs::read(&file).test_value("read materialized conflict view"),
                )
                .as_str()
            )
        );
        assert_eq!(
            partial.conflicts[0]
                .decisions
                .as_ref()
                .test_value("partial chunk decision exists")
                .len(),
            1
        );

        let final_result = resolve_carried_chunk_locked(
            &paths,
            "main",
            &root,
            "tracked.txt",
            second,
            "refs/heads/topic",
        )
        .test_value("resolve final conflict chunk");
        assert_eq!(
            final_result,
            json!([{
                "status": "resolved",
                "path": "tracked.txt",
                "chunk": second,
                "accepted": "refs/heads/topic"
            }])
        );
        assert_eq!(
            fs::read(&file).test_value("read fully resolved worktree"),
            b"top\nAAA\nmid\nYYY\nbot\n"
        );
        assert!(conflicts::read_conflict_store(&conflict_path)
            .test_value("read resolved conflict store")
            .0
            .conflicts
            .is_empty());
        let cache = resolution_cache::read_workspace_resolution_cache(&paths)
            .test_value("read workspace resolution cache");
        assert!(cache.entries.contains_key("file:test-triple"));
        assert!(cache.entries.contains_key(&format!("chunk:{first}")));
        assert!(cache.entries.contains_key(&format!("chunk:{second}")));
    }

    #[test]
    fn whole_file_carried_resolution_heals_before_accepting_worktree() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-review-whole-resolution-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let markers = b"<<<<<<< main\nours\n=======\ntheirs\n>>>>>>> topic\n";
        let record = CarriedConflict {
            path: "tracked.txt".to_owned(),
            current_ref: Some(conflicts::SideRef {
                r#ref: "refs/heads/main".to_owned(),
                name: "main".to_owned(),
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: true,
                commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                extra: std::collections::BTreeMap::new(),
            }),
            other_ref: Some(conflicts::SideRef {
                r#ref: "refs/heads/topic".to_owned(),
                name: "topic".to_owned(),
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: false,
                commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
                extra: std::collections::BTreeMap::new(),
            }),
            cls: vec!["default".to_owned()],
            base: Some(conflicts::encode_base64(b"base\n")),
            ours: Some(conflicts::encode_base64(b"ours\n")),
            theirs: Some(conflicts::encode_base64(b"theirs\n")),
            base_mode: Some("100644".to_owned()),
            ours_mode: Some("100644".to_owned()),
            theirs_mode: Some("100644".to_owned()),
            materialized: Some(conflicts::encode_base64(markers)),
            view_flushed: Some(false),
            created_at: "2026-09-29T00:00:00.000Z".to_owned(),
            origin: Some("carry".to_owned()),
            triple_hash: Some("whole-test".to_owned()),
            decisions: None,
            extra: std::collections::BTreeMap::new(),
        };
        conflicts::write_conflict_store(&conflict_path, vec![record])
            .test_value("write conflict store fixture");
        fs::write(root.join("tracked.txt"), b"base\n").test_value("write base worktree fixture");
        let worktree_request = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Worktree,
        };
        let (store, existed) = conflicts::read_conflict_store(&conflict_path)
            .test_value("read conflict store fixture");
        let failed = resolve_locked(
            ResolveExecution {
                repository: &repository,
                repo_root: &root,
                request: &worktree_request,
                relative: "tracked.txt",
                conflict_path: Some(&conflict_path),
                cache_paths: Some(&paths),
                worktree: Some("main"),
            },
            store,
            existed,
        )
        .err()
        .test_value("healed markers must prevent accepting stale base bytes");
        assert!(failed.to_string().contains("conflict markers remain"));
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("read healed worktree"),
            markers
        );
        let (healed, _) =
            conflicts::read_conflict_store(&conflict_path).test_value("read healed conflict store");
        assert_eq!(healed.conflicts[0].view_flushed, Some(true));

        let ref_request = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Reference("refs/heads/topic".to_owned()),
        };
        let result = resolve_locked(
            ResolveExecution {
                repository: &repository,
                repo_root: &root,
                request: &ref_request,
                relative: "tracked.txt",
                conflict_path: Some(&conflict_path),
                cache_paths: Some(&paths),
                worktree: Some("main"),
            },
            healed,
            true,
        )
        .test_value("whole-file ref resolution without index stages");
        assert_eq!(
            result,
            json!([{
                "status": "resolved",
                "path": "tracked.txt"
            }])
        );
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("read resolved worktree"),
            b"theirs\n"
        );
        assert!(conflicts::read_conflict_store(&conflict_path)
            .test_value("read resolved conflict store")
            .0
            .conflicts
            .is_empty());
    }

    fn legacy_record(path: &str) -> Value {
        json!({
            "path": path,
            "currentRef": "refs/heads/main",
            "otherRef": "refs/heads/topic",
            "base": "YmFzZQo=",
            "ours": "b3Vycwo=",
            "theirs": "dGhlaXJzCg==",
            "baseMode": 33188,
            "oursMode": 33188,
            "theirsMode": 33188,
            "tripleHash": "legacy-decimal-triple",
            "futureRecordField": {"retained": true}
        })
    }

    #[cfg(unix)]
    fn create_worktree_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_worktree_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    #[cfg(not(any(unix, windows)))]
    fn create_worktree_symlink(_target: &Path, _link: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other(
            "worktree symlinks are unsupported on this platform",
        ))
    }

    #[test]
    fn legacy_whole_file_resolution_handles_two_records_without_rewriting_survivor() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-two-records-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let first = legacy_record("first.txt");
        let second = legacy_record("second.txt");
        let input = json!({
            "version": 3,
            "futureStoreField": {"retained": true},
            "conflicts": [first, second]
        });
        fs::write(
            &conflict_path,
            serde_json::to_vec(&input).test_value("serialize conflict store fixture"),
        )
        .test_value("write conflict store fixture");
        let first_file = root.join("first.txt");
        let second_file = root.join("second.txt");
        fs::write(&first_file, b"first before\n").test_value("write first worktree fixture");
        fs::write(&second_file, b"second before\n").test_value("write second worktree fixture");

        let first_target = conflicts::read_legacy_conflict_target(&conflict_path, "first.txt")
            .test_value("read first conflict target")
            .test_value("first conflict target exists");
        let request = ResolveRequest {
            file: "first.txt".to_owned(),
            choice: Choice::Reference("refs/heads/topic".to_owned()),
        };
        resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &request,
            "first.txt",
            &conflict_path,
            first_target,
        )
        .test_value("resolve first legacy conflict");

        let after_first: Value = serde_json::from_slice(
            &fs::read(&conflict_path).test_value("read first updated conflict store"),
        )
        .test_value("parse first updated conflict store");
        assert_eq!(after_first["conflicts"], json!([second]));
        assert_eq!(
            fs::read(&first_file).test_value("read first resolved worktree"),
            b"theirs\n"
        );
        assert_eq!(
            fs::read(&second_file).test_value("read second unchanged worktree"),
            b"second before\n"
        );

        let second_target = conflicts::read_legacy_conflict_target(&conflict_path, "second.txt")
            .test_value("read second conflict target")
            .test_value("second conflict target exists");
        let second_request = ResolveRequest {
            file: "second.txt".to_owned(),
            choice: Choice::Reference("refs/heads/topic".to_owned()),
        };
        resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &second_request,
            "second.txt",
            &conflict_path,
            second_target,
        )
        .test_value("resolve second legacy conflict");

        let after_second: Value = serde_json::from_slice(
            &fs::read(&conflict_path).test_value("read second updated conflict store"),
        )
        .test_value("parse second updated conflict store");
        assert_eq!(after_second["conflicts"], json!([]));
        assert_eq!(
            fs::read(&second_file).test_value("read second resolved worktree"),
            b"theirs\n"
        );
    }

    #[test]
    fn legacy_whole_file_delete_refuses_symlink_before_mutation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-symlink-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let mut input_record = legacy_record("tracked.txt");
        input_record["theirs"] = Value::Null;
        input_record
            .as_object_mut()
            .test_value("legacy conflict fixture is a JSON object")
            .remove("theirsMode");
        let input = json!({
            "version": 3,
            "conflicts": [input_record]
        });
        fs::write(
            &conflict_path,
            serde_json::to_vec(&input).test_value("serialize conflict store fixture"),
        )
        .test_value("write conflict store fixture");
        let target_file = root.join("symlink-target.txt");
        let worktree_file = root.join("tracked.txt");
        fs::write(&target_file, b"symlink target\n").test_value("write symlink target fixture");
        if create_worktree_symlink(Path::new("symlink-target.txt"), &worktree_file).is_err() {
            return;
        }
        let before_store = fs::read(&conflict_path).test_value("read original conflict store");
        let before_target =
            fs::read_link(&worktree_file).test_value("read original symlink target");
        let before_bytes = fs::read(&worktree_file).test_value("read original worktree bytes");
        let target = conflicts::read_legacy_conflict_target(&conflict_path, "tracked.txt")
            .test_value("read legacy conflict target")
            .test_value("legacy conflict target exists");
        let request = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Reference("refs/heads/topic".to_owned()),
        };

        let error = resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &request,
            "tracked.txt",
            &conflict_path,
            target,
        )
        .err()
        .test_value("legacy delete must refuse a symlink worktree snapshot");

        assert!(error.to_string().contains("regular worktree file"));
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged conflict store"),
            before_store
        );
        assert_eq!(
            fs::read_link(&worktree_file).test_value("read unchanged symlink target"),
            before_target
        );
        assert_eq!(
            fs::read(&worktree_file).test_value("read unchanged worktree bytes"),
            before_bytes
        );
    }

    #[test]
    fn legacy_whole_file_present_side_requires_mode_when_worktree_is_missing() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-missing-mode-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let mut input_record = legacy_record("tracked.txt");
        input_record
            .as_object_mut()
            .test_value("legacy conflict fixture is a JSON object")
            .remove("oursMode");
        let input = json!({
            "version": 3,
            "conflicts": [input_record]
        });
        fs::write(
            &conflict_path,
            serde_json::to_vec(&input).test_value("serialize conflict store fixture"),
        )
        .test_value("write conflict store fixture");
        let worktree_file = root.join("tracked.txt");
        let before_store = fs::read(&conflict_path).test_value("read original conflict store");
        let before_file = fs::symlink_metadata(&worktree_file)
            .map(|metadata| metadata.file_type())
            .err()
            .map(|error| error.kind());
        let target = conflicts::read_legacy_conflict_target(&conflict_path, "tracked.txt")
            .test_value("read legacy conflict target")
            .test_value("legacy conflict target exists");
        let request = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Current,
        };

        let error = resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &request,
            "tracked.txt",
            &conflict_path,
            target,
        )
        .err()
        .test_value("legacy present side without mode must refuse missing worktree creation");

        assert!(error.to_string().contains("stored mode"));
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged conflict store"),
            before_store
        );
        assert_eq!(
            fs::symlink_metadata(&worktree_file)
                .map(|metadata| metadata.file_type())
                .err()
                .map(|error| error.kind()),
            before_file
        );
    }

    #[test]
    fn legacy_whole_file_resolution_accepts_exact_stored_ref_and_preserves_survivor() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-whole-terminal-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let survivor = json!({
            "path": "survivor.txt",
            "cls": ["default"],
            "base": null,
            "ours": "c3Vydml2b3IK",
            "theirs": null,
            "createdAt": "2026-09-29T00:00:00.000Z",
            "futureRecordField": {"retained": ["as", "parsed", "JSON"]}
        });
        let input = json!({
            "version": 3,
            "futureStoreField": {"retained": true},
            "conflicts": [legacy_record("tracked.txt"), survivor]
        });
        fs::write(
            &conflict_path,
            serde_json::to_vec(&input).test_value("serialize conflict store fixture"),
        )
        .test_value("write conflict store fixture");
        let file = root.join("tracked.txt");
        fs::write(&file, b"before\n").test_value("write original worktree fixture");
        let before_bytes = fs::read(&file).test_value("read original worktree fixture");
        let target = conflicts::read_legacy_conflict_target(&conflict_path, "tracked.txt")
            .test_value("read legacy conflict target")
            .test_value("legacy conflict target exists");
        let request = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Reference("refs/heads/topic".to_owned()),
        };

        let result = resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &request,
            "tracked.txt",
            &conflict_path,
            target,
        )
        .test_value("resolve legacy conflict by stored ref");

        assert_eq!(
            result,
            json!([{
                "status": "resolved",
                "path": "tracked.txt",
                "accepted": "refs/heads/topic"
            }])
        );
        assert_eq!(before_bytes, b"before\n");
        assert_eq!(
            fs::read(&file).test_value("read resolved worktree"),
            b"theirs\n"
        );
        let after: Value = serde_json::from_slice(
            &fs::read(&conflict_path).test_value("read updated conflict store"),
        )
        .test_value("parse updated conflict store");
        assert_eq!(after["version"], input["version"]);
        assert_eq!(after["futureStoreField"], input["futureStoreField"]);
        assert_eq!(after["conflicts"], json!([survivor]));
    }

    #[test]
    fn legacy_whole_file_invalid_choice_mode_and_unflushed_worktree_fail_before_mutation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-preflight-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let file = root.join("tracked.txt");
        fs::write(&file, b"edited\n").test_value("write worktree fixture");

        let input = json!({
            "version": 3,
            "conflicts": [legacy_record("tracked.txt")]
        });
        fs::write(
            &conflict_path,
            serde_json::to_vec(&input).test_value("serialize conflict store fixture"),
        )
        .test_value("write conflict store fixture");
        let before_store = fs::read(&conflict_path).test_value("read original conflict store");
        let before_file = fs::read(&file).test_value("read original worktree");
        let target = conflicts::read_legacy_conflict_target(&conflict_path, "tracked.txt")
            .test_value("read legacy conflict target")
            .test_value("legacy conflict target exists");
        let invalid_reference = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Reference("refs/heads/missing".to_owned()),
        };
        let error = resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &invalid_reference,
            "tracked.txt",
            &conflict_path,
            target,
        )
        .err()
        .test_value("unknown legacy reference must fail before mutation");
        assert!(error.to_string().contains("is not a side"));
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged conflict store"),
            before_store
        );
        assert_eq!(
            fs::read(&file).test_value("read unchanged worktree"),
            before_file
        );

        let mut unsupported = legacy_record("tracked.txt");
        unsupported["oursMode"] = json!(33196);
        fs::write(
            &conflict_path,
            serde_json::to_vec(&json!({
                "version": 3,
                "conflicts": [unsupported]
            }))
            .test_value("serialize unsupported-mode fixture"),
        )
        .test_value("write unsupported-mode fixture");
        let before_unsupported =
            fs::read(&conflict_path).test_value("read unsupported-mode fixture");
        let mode_error = conflicts::read_legacy_conflict_target(&conflict_path, "tracked.txt")
            .err()
            .test_value("unsupported legacy mode must fail before mutation");
        assert!(mode_error.to_string().contains("unsupported Git file mode"));
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged unsupported-mode fixture"),
            before_unsupported
        );
        assert_eq!(
            fs::read(&file).test_value("read unchanged worktree"),
            before_file
        );

        let mut unflushed = legacy_record("tracked.txt");
        unflushed["viewFlushed"] = json!(false);
        fs::write(
            &conflict_path,
            serde_json::to_vec(&json!({
                "version": 3,
                "conflicts": [unflushed]
            }))
            .test_value("serialize unflushed-view fixture"),
        )
        .test_value("write unflushed-view fixture");
        let before_unflushed_store =
            fs::read(&conflict_path).test_value("read unflushed-view fixture");
        let target = conflicts::read_legacy_conflict_target(&conflict_path, "tracked.txt")
            .test_value("read legacy conflict target")
            .test_value("legacy conflict target exists");
        let worktree = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Worktree,
        };
        let unflushed_error = resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &worktree,
            "tracked.txt",
            &conflict_path,
            target,
        )
        .err()
        .test_value("unflushed legacy worktree must fail before mutation");
        assert!(unflushed_error.to_string().contains("unflushed view"));
        assert_eq!(
            fs::read(&conflict_path).test_value("read unchanged conflict store"),
            before_unflushed_store
        );
        assert_eq!(
            fs::read(&file).test_value("read unchanged worktree"),
            before_file
        );
    }

    #[test]
    fn legacy_whole_file_store_write_failure_restores_worktree_snapshot() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-rollback-{unique}"));
        let _cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create repository fixture directory");
        git2::Repository::init(&root).test_value("initialize repository fixture");
        let repository = GitRepository::discover(&root).test_value("discover repository fixture");
        let paths = WorkspacePaths::from_repo_root(&root);
        let source_path = paths.conflicts_path("main");
        fs::create_dir_all(
            source_path
                .parent()
                .test_value("conflict store has a parent directory"),
        )
        .test_value("create conflict store directory");
        let input = json!({
            "version": 3,
            "conflicts": [legacy_record("tracked.txt")]
        });
        fs::write(
            &source_path,
            serde_json::to_vec(&input).test_value("serialize conflict store fixture"),
        )
        .test_value("write conflict store fixture");
        let target = conflicts::read_legacy_conflict_target(&source_path, "tracked.txt")
            .test_value("read legacy conflict target")
            .test_value("legacy conflict target exists");
        fs::remove_file(&source_path).test_value("remove conflict store fixture");
        fs::create_dir(&source_path).test_value("create blocking conflict-store directory");
        let file = root.join("tracked.txt");
        fs::write(&file, b"before rollback\n").test_value("write worktree fixture");
        let before_file = fs::read(&file).test_value("read original worktree");
        let request = ResolveRequest {
            file: "tracked.txt".to_owned(),
            choice: Choice::Reference("refs/heads/topic".to_owned()),
        };

        let error = resolve_legacy_carried_whole_locked(
            &repository,
            &root,
            &request,
            "tracked.txt",
            &source_path,
            target,
        )
        .err()
        .test_value("store write failure must fail");

        assert!(error.to_string().contains("could not replace sidecar"));
        assert_eq!(
            fs::read(&file).test_value("read worktree after rollback"),
            before_file
        );
        assert!(source_path.is_dir());
    }

    fn staged_apply_fixture(
        name: &str,
    ) -> (
        PathBuf,
        TempRoot,
        GitRepository,
        WorkspacePaths,
        CarriedConflict,
    ) {
        use std::collections::BTreeMap;
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .test_value("system clock is after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-staged-apply-{name}-{unique}"));
        let cleanup = TempRoot(root.clone());
        fs::create_dir_all(&root).test_value("create staged apply fixture root");
        git2::Repository::init(&root).test_value("init git repo for staged apply fixture");
        let repository = GitRepository::discover(&root).test_value("discover git repo");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::create_dir_all(
            conflict_path
                .parent()
                .test_value("conflict path has parent"),
        )
        .test_value("create conflict store parent");
        let conflict = CarriedConflict {
            path: "tracked.txt".to_owned(),
            current_ref: Some(conflicts::SideRef {
                r#ref: "refs/heads/main".to_owned(),
                name: "main".to_owned(),
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: true,
                commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                extra: BTreeMap::new(),
            }),
            other_ref: Some(conflicts::SideRef {
                r#ref: "refs/heads/topic".to_owned(),
                name: "topic".to_owned(),
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: false,
                commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
                extra: BTreeMap::new(),
            }),
            cls: vec!["default".to_owned()],
            base: Some(conflicts::encode_base64(b"top\nORIG\nmid\nORIG2\nbot\n")),
            ours: Some(conflicts::encode_base64(b"top\nAAA\nmid\nXXX\nbot\n")),
            theirs: Some(conflicts::encode_base64(b"top\nBBB\nmid\nYYY\nbot\n")),
            base_mode: Some("100644".to_owned()),
            ours_mode: Some("100644".to_owned()),
            theirs_mode: Some("100644".to_owned()),
            materialized: None,
            view_flushed: None,
            created_at: "2026-09-29T00:00:00.000Z".to_owned(),
            origin: Some("carry".to_owned()),
            triple_hash: Some("staged-triple-hash".to_owned()),
            decisions: None,
            extra: BTreeMap::new(),
        };
        conflicts::write_conflict_store(&conflict_path, vec![conflict.clone()])
            .test_value("write staged apply conflict fixture");
        fs::write(
            root.join("tracked.txt"),
            b"<<<<<<< ours\nAAA\n=======\nBBB\n>>>>>>> theirs\n",
        )
        .test_value("write initial conflicted worktree");
        (root, cleanup, repository, paths, conflict)
    }

    #[test]
    fn staged_apply_succeeds_and_records_cache_only_on_apply() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("happy");
        let worktree_bytes = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let guard = capture_staged_conflict_guard(&conflict, Some(&worktree_bytes))
            .test_value("capture staged guard");
        assert_eq!(guard.expected_unresolved_chunks.len(), 2);
        // No cache entry exists before Apply.
        assert!(!paths.resolution_cache_path().exists());

        let resolved = b"top\nAAA\nBBB\nmid\nYYY\nbot\n".to_vec();
        let input = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(resolved.clone()),
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };
        let receipt = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &input,
        )
        .test_value("guarded staged apply should succeed");
        assert_eq!(receipt[0]["status"], "resolved");
        assert_eq!(receipt[0]["accepted"], "staged-resolve");
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("read resolved worktree"),
            resolved
        );
        let (store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
            .test_value("read cleared conflict store");
        assert!(store.conflicts.is_empty());
        let cache = resolution_cache::read_workspace_resolution_cache(&paths)
            .test_value("read resolution cache after apply");
        let cached = cache.entries.get("file:staged-triple-hash");
        match cached {
            Some(resolution_cache::ResolutionCacheValue::Whole(entry)) => {
                assert_eq!(entry.provenance, "staged-resolve");
                assert_eq!(
                    entry
                        .decoded_resolution("file:staged-triple-hash")
                        .test_value("decode cached bytes"),
                    Some(resolved)
                );
            }
            other => panic!("expected whole-file cache entry after accepted Apply, got {other:?}"),
        }
    }

    #[test]
    fn staged_apply_rejects_external_worktree_edit_under_lock() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("ext-edit");
        let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let guard =
            capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
        // External editor modifies worktree after draft capture.
        fs::write(root.join("tracked.txt"), b"external manual edit\n")
            .test_value("write external edit");
        let input = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };
        let error = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &input,
        )
        .expect_err("external worktree edit must fail Apply");
        assert!(error.to_string().contains("worktree"));
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("read preserved external edit"),
            b"external manual edit\n"
        );
        let (store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
            .test_value("read unchanged conflict store");
        assert_eq!(store.conflicts.len(), 1);
        assert!(!paths.resolution_cache_path().exists());
    }

    #[test]
    fn staged_apply_rejects_concurrent_decision_and_finalization() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("concurrent");
        let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let guard =
            capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
        let first_chunk = guard.expected_unresolved_chunks[0].clone();

        // Concurrent CLI chunk decision modifies decisions while keeping file present.
        let mut updated = conflict.clone();
        let mut decisions = std::collections::BTreeMap::new();
        decisions.insert(
            first_chunk,
            conflicts::ChunkDecision {
                kind: "take-ref".to_owned(),
                r#ref: "ours".to_owned(),
            },
        );
        updated.decisions = Some(decisions);
        conflicts::write_conflict_store(&paths.conflicts_path("main"), vec![updated])
            .test_value("write concurrent decision");

        let input = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };
        let decision_err = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &input,
        )
        .expect_err("concurrent chunk decision must reject stale Apply");
        assert!(decision_err.to_string().contains("decisions"));
        assert!(!paths.resolution_cache_path().exists());

        // Concurrent finalization removes the conflict record completely.
        conflicts::write_conflict_store(&paths.conflicts_path("main"), vec![])
            .test_value("clear conflict store concurrently");
        let gone_err = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &input,
        )
        .expect_err("concurrently finalized conflict must reject Apply");
        assert!(gone_err.to_string().contains("finalized"));
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("worktree unchanged"),
            original
        );
        assert!(!paths.resolution_cache_path().exists());
    }

    #[test]
    fn staged_apply_rejects_incomplete_chunks_and_markers() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("incomplete");
        let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let guard =
            capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");

        let incomplete = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
            resolved_chunks: vec![guard.expected_unresolved_chunks[0].clone()],
            provenance: "staged-resolve".to_owned(),
        };
        let incomplete_err = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &incomplete,
        )
        .expect_err("missing unresolved chunk must reject Apply");
        assert!(incomplete_err.to_string().contains("incomplete"));

        let marked = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(b"<<<<<<< ours\nAAA\n=======\nBBB\n>>>>>>> theirs\n".to_vec()),
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };
        let marker_err = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &marked,
        )
        .expect_err("conflict markers must reject Apply");
        assert!(marker_err.to_string().contains("conflict markers"));
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("worktree unchanged"),
            original
        );
        assert!(!paths.resolution_cache_path().exists());
    }

    #[test]
    fn staged_apply_rolls_back_worktree_and_conflict_store_on_cache_write_failure() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("cache-rollback");
        let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let original_store_bytes =
            fs::read(paths.conflicts_path("main")).test_value("read original conflict store");
        let guard =
            capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");

        // Block resolution-cache.json with a directory so Step C fails after worktree + store writes.
        let cache_path = paths.resolution_cache_path();
        fs::create_dir_all(&cache_path).test_value("create blocking cache directory");

        let input = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };
        let error = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &input,
        )
        .expect_err("cache write failure must fail Apply and roll back");
        assert!(!error.to_string().is_empty());
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("worktree restored after cache failure"),
            original
        );
        let (restored_store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
            .test_value("conflict store restored after cache failure");
        assert_eq!(restored_store.conflicts.len(), 1);
        assert_eq!(restored_store.conflicts[0].path, "tracked.txt");
        assert!(!original_store_bytes.is_empty());
    }

    #[test]
    fn staged_apply_rolls_back_worktree_on_conflict_store_write_failure() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("store-rollback");
        let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let guard =
            capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
        let input = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };

        let error = apply_staged_resolution_locked_with_writer(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &input,
            |_path, _store| {
                Err(ResolveError::Failed(
                    "injected store write failure".to_owned(),
                ))
            },
        )
        .expect_err("store write failure must fail Apply and roll back worktree");
        assert!(error.to_string().contains("injected store write failure"));
        assert_eq!(
            fs::read(root.join("tracked.txt")).test_value("worktree restored after store failure"),
            original
        );
        let (store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
            .test_value("conflict store preserved after store write failure");
        assert_eq!(store.conflicts.len(), 1);
        assert!(
            !paths.resolution_cache_path().exists(),
            "cache must not be written when conflict store persistence fails"
        );
    }

    #[test]
    fn staged_apply_supports_delete_resolution_and_keeps_sibling_conflicts() {
        let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("delete-res");
        let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
        let guard =
            capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
        let conflict_path = paths.conflicts_path("main");
        let mut second = conflict.clone();
        second.path = "other.txt".to_owned();
        conflicts::write_conflict_store(&conflict_path, vec![conflict, second])
            .test_value("write two-conflict store");

        let delete_input = StagedResolutionInput {
            file: "tracked.txt".to_owned(),
            guard: guard.clone(),
            resolved_bytes: None,
            resolved_chunks: guard.expected_unresolved_chunks.clone(),
            provenance: "staged-resolve".to_owned(),
        };
        let receipt = apply_staged_resolution_locked(
            &repository,
            &paths,
            "main",
            &root,
            "tracked.txt",
            &delete_input,
        )
        .test_value("staged delete resolution should succeed");
        assert_eq!(receipt[0]["status"], "resolved");
        assert!(!root.join("tracked.txt").exists());
        let (remaining, _) = conflicts::read_conflict_store(&conflict_path)
            .test_value("read remaining conflict store");
        assert_eq!(remaining.conflicts.len(), 1);
        assert_eq!(remaining.conflicts[0].path, "other.txt");
        assert!(!original.is_empty());
    }
}
