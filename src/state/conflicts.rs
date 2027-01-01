use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::review_conflict_chunks::{chunks_of, ConflictChunk};
pub use crate::review_conflict_chunks::{conflict_chunk_id, ChunkDecision};
use crate::sidecar::{self, SidecarError};
use crate::workspace_paths::WorkspacePaths;

pub const CARRIED_CONFLICTS_VERSION: u32 = 3;
pub const CARRY_JOURNAL_VERSION: u32 = 1;

pub(crate) fn contains_conflict_marker(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut phases: BTreeMap<usize, u8> = BTreeMap::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(size) = opening_conflict_fence_size(line) {
            phases.entry(size).or_insert(1);
            continue;
        }
        if line.len() >= 7 && line.iter().all(|byte| *byte == b'=') {
            if let Some(phase) = phases.get_mut(&line.len()) {
                if *phase == 1 {
                    *phase = 2;
                }
            }
            continue;
        }
        if let Some(size) = closing_conflict_fence_size(line) {
            if phases.get(&size) == Some(&2) {
                return true;
            }
        }
    }
    false
}

fn opening_conflict_fence_size(line: &[u8]) -> Option<usize> {
    let size = line.iter().take_while(|byte| **byte == b'<').count();
    (size >= 7 && line.get(size).copied() != Some(b'<')).then_some(size)
}

fn closing_conflict_fence_size(line: &[u8]) -> Option<usize> {
    let size = line.iter().take_while(|byte| **byte == b'>').count();
    (size >= 7 && line.get(size).copied() != Some(b'>')).then_some(size)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CarriedConflictStore {
    pub version: u32,
    pub conflicts: Vec<CarriedConflict>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SideRef {
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub name: String,
    pub kind: String,
    pub location: String,
    pub commit: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CarriedConflict {
    pub path: String,
    #[serde(rename = "mineRef", skip_serializing_if = "Option::is_none")]
    pub mine_ref: Option<SideRef>,
    #[serde(rename = "otherRef", skip_serializing_if = "Option::is_none")]
    pub other_ref: Option<SideRef>,
    #[serde(default)]
    pub cls: Vec<String>,
    pub base: Option<String>,
    pub mine: Option<String>,
    pub other: Option<String>,
    #[serde(rename = "baseMode", skip_serializing_if = "Option::is_none")]
    pub base_mode: Option<String>,
    #[serde(rename = "mineMode", skip_serializing_if = "Option::is_none")]
    pub mine_mode: Option<String>,
    #[serde(rename = "otherMode", skip_serializing_if = "Option::is_none")]
    pub other_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized: Option<String>,
    #[serde(
        rename = "viewFlushed",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub view_flushed: Option<bool>,
    #[serde(rename = "createdAt", default)]
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(
        rename = "tripleHash",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub triple_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<BTreeMap<String, ChunkDecision>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

pub const CONFLICTS_VERSION: u32 = 3;

#[derive(Debug, Deserialize)]
pub struct CarryJournal {
    pub version: u32,
    pub files: Vec<CarryJournalFile>,
}

#[derive(Debug, Deserialize)]
pub struct CarryJournalFile {
    #[serde(rename = "repoRel")]
    pub repo_rel: String,
    pub cls: Vec<String>,
    pub action: String,
    pub base: Option<String>,
    pub mine: Option<String>,
}

pub fn read_carried_conflicts(path: &Path) -> Result<Vec<CarriedConflict>, SidecarError> {
    let (store, _) = read_conflict_store(path)?;
    Ok(store.conflicts)
}

pub fn read_conflict_store(path: &Path) -> Result<(CarriedConflictStore, bool), SidecarError> {
    let fallback = json!({
        "version": CONFLICTS_VERSION,
        "conflicts": [],
    });
    let (raw, existed) = sidecar::read_json_strict(path, fallback)?;
    if !existed {
        return Ok((
            CarriedConflictStore {
                version: CONFLICTS_VERSION,
                conflicts: Vec::new(),
                extra: BTreeMap::new(),
            },
            false,
        ));
    }
    validate_raw_conflict_store(path, &raw)?;
    let store = sidecar::parse_json_value(path, &raw)?;
    Ok((store, existed))
}

pub fn write_conflict_store(
    path: &Path,
    conflicts: Vec<CarriedConflict>,
) -> Result<(), SidecarError> {
    write_conflict_store_state(
        path,
        &CarriedConflictStore {
            version: CONFLICTS_VERSION,
            conflicts,
            extra: BTreeMap::new(),
        },
    )
}

pub fn write_conflict_store_state(
    path: &Path,
    store: &CarriedConflictStore,
) -> Result<(), SidecarError> {
    if store.version != CONFLICTS_VERSION {
        return Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected: CONFLICTS_VERSION,
            found: store.version,
        });
    }
    let raw = serde_json::to_value(store).map_err(|source| SidecarError::Write {
        path: path.to_path_buf(),
        source: Box::new(source),
    })?;
    validate_raw_conflict_store(path, &raw)?;
    sidecar::write_json_atomic(path, store)
}

const SUPPORTED_MODES: [&str; 4] = ["100644", "100755", "120000", "160000"];
const SUPPORTED_ORIGINS: [&str; 8] = [
    "stream-rebase",
    "pull",
    "sync-step",
    "carry",
    "branch-divergence",
    "stream-merge",
    "sidequest-finish",
    "sidequest-refresh",
];

fn schema_error(path: &Path, message: impl Into<String>) -> SidecarError {
    SidecarError::Parse {
        path: path.to_path_buf(),
        source: serde_json::Error::io(io::Error::new(io::ErrorKind::InvalidData, message.into())),
    }
}

fn object<'a>(
    path: &Path,
    value: &'a Value,
    field: &str,
) -> Result<&'a serde_json::Map<String, Value>, SidecarError> {
    value
        .as_object()
        .ok_or_else(|| schema_error(path, format!("{field} must be an object")))
}

fn required_string<'a>(
    path: &Path,
    record: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a str, SidecarError> {
    record
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| schema_error(path, format!("{field} must be a string")))
}

fn required_nullable_string(
    path: &Path,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<(), SidecarError> {
    match record.get(field) {
        Some(Value::Null) | Some(Value::String(_)) => Ok(()),
        _ => Err(schema_error(
            path,
            format!("{field} must be a string or null"),
        )),
    }
}

fn validate_side_ref(
    path: &Path,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<(), SidecarError> {
    let side = object(
        path,
        record
            .get(field)
            .ok_or_else(|| schema_error(path, format!("{field} must be a SideRef object")))?,
        field,
    )?;
    required_string(path, side, "ref")?;
    required_string(path, side, "name")?;
    let kind = required_string(path, side, "kind")?;
    if !matches!(
        kind,
        "stream" | "remote-branch" | "branch" | "commit" | "shelf"
    ) {
        return Err(schema_error(
            path,
            format!("{field}.kind is not a supported SideRef kind"),
        ));
    }
    let location = required_string(path, side, "location")?;
    if !matches!(location, "local" | "remote") {
        return Err(schema_error(
            path,
            format!("{field}.location is not a supported SideRef location"),
        ));
    }
    required_string(path, side, "commit")?;
    Ok(())
}

fn validate_raw_conflict_store(path: &Path, raw: &Value) -> Result<(), SidecarError> {
    let store = object(path, raw, "conflict store")?;
    let version = store
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| schema_error(path, "conflict store version must be an integer"))?;
    if version != CONFLICTS_VERSION as u64 {
        return Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected: CONFLICTS_VERSION,
            found: version as u32,
        });
    }
    let records = store
        .get("conflicts")
        .and_then(Value::as_array)
        .ok_or_else(|| schema_error(path, "conflicts must be an array"))?;
    for (index, value) in records.iter().enumerate() {
        let record_path = format!("conflicts[{index}]");
        let record = object(path, value, &record_path)?;
        if !["base", "mine", "other"]
            .iter()
            .all(|side| record.contains_key(*side))
        {
            return Err(schema_error(
                path,
                format!("{record_path} does not have the sides base, mine, and other. An older sd version wrote it. Run `sd abort` to back it up and clear it, or resolve the conflict with that version"),
            ));
        }
        required_string(path, record, "path")?;
        let cls = record
            .get("cls")
            .and_then(Value::as_array)
            .ok_or_else(|| schema_error(path, format!("{record_path}.cls must be an array")))?;
        if !cls.iter().all(Value::is_string) {
            return Err(schema_error(
                path,
                format!("{record_path}.cls must contain only strings"),
            ));
        }
        required_nullable_string(path, record, "base")?;
        required_nullable_string(path, record, "mine")?;
        required_nullable_string(path, record, "other")?;
        required_string(path, record, "createdAt")?;
        if let Some(origin) = record.get("origin") {
            let origin = origin.as_str().ok_or_else(|| {
                schema_error(
                    path,
                    format!("{record_path}.origin must be a supported conflict origin"),
                )
            })?;
            if !SUPPORTED_ORIGINS.contains(&origin) {
                return Err(schema_error(
                    path,
                    format!("{record_path}.origin is not a supported conflict origin"),
                ));
            }
        }
        if let Some(materialized) = record.get("materialized") {
            if !materialized.is_null() && !materialized.is_string() {
                return Err(schema_error(
                    path,
                    format!("{record_path}.materialized must be a string or null"),
                ));
            }
        }
        if let Some(view_flushed) = record.get("viewFlushed") {
            if !view_flushed.is_boolean() {
                return Err(schema_error(
                    path,
                    format!("{record_path}.viewFlushed must be a boolean"),
                ));
            }
        }
        for field in ["mineRef", "otherRef"] {
            if record.contains_key(field) {
                validate_side_ref(path, record, field)?;
            }
        }
        if let Some(triple_hash) = record.get("tripleHash") {
            if !triple_hash.is_string() {
                return Err(schema_error(
                    path,
                    format!("{record_path}.tripleHash must be a string"),
                ));
            }
        }
        for field in ["baseMode", "mineMode", "otherMode"] {
            if let Some(mode) = record.get(field) {
                if !mode.is_null()
                    && !mode
                        .as_str()
                        .is_some_and(|value| SUPPORTED_MODES.contains(&value))
                {
                    return Err(schema_error(
                        path,
                        format!("{record_path}.{field} must be a supported Git file mode or null"),
                    ));
                }
            }
        }
        if let Some(decisions) = record.get("decisions") {
            let decisions = object(path, decisions, &format!("{record_path}.decisions"))?;
            for (chunk_id, decision) in decisions {
                let decision = object(
                    path,
                    decision,
                    &format!("{record_path}.decisions.{chunk_id}"),
                )?;
                if decision.get("kind") != Some(&Value::String("take-ref".to_owned()))
                    || !matches!(
                        decision.get("ref").and_then(Value::as_str),
                        Some("base" | "mine" | "other")
                    )
                {
                    return Err(schema_error(
                        path,
                        format!("{record_path}.decisions.{chunk_id} is invalid"),
                    ));
                }
            }
        }
    }
    Ok(())
}

pub fn mode_to_git(mode: Option<&str>) -> Result<Option<i32>, String> {
    match mode {
        None | Some("100644") => Ok(mode.map(|_| 0o100644)),
        Some("100755") => Ok(Some(0o100755)),
        Some("120000") => Ok(Some(0o120000)),
        Some("160000") => Ok(Some(0o160000)),
        Some(value) => Err(format!("unsupported Git file mode {value:?}")),
    }
}

pub fn mode_from_git(mode: Option<i32>) -> Result<Option<String>, String> {
    match mode {
        None => Ok(None),
        Some(0o100644) => Ok(Some("100644".to_owned())),
        Some(0o100755) => Ok(Some("100755".to_owned())),
        Some(0o120000) => Ok(Some("120000".to_owned())),
        Some(0o160000) => Ok(Some("160000".to_owned())),
        Some(value) => Err(format!("unsupported Git file mode {value:o}")),
    }
}

pub fn read_carry_journal(path: &Path) -> Result<Option<CarryJournal>, SidecarError> {
    let fallback = CarryJournal {
        version: CARRY_JOURNAL_VERSION,
        files: Vec::new(),
    };
    let (journal, existed) = sidecar::read_json_strict(path, fallback)?;
    if !existed {
        return Ok(None);
    }
    if journal.version != CARRY_JOURNAL_VERSION {
        return Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected: CARRY_JOURNAL_VERSION,
            found: journal.version,
        });
    }
    Ok(Some(journal))
}

pub fn depot_to_repo_relative(path: &str) -> String {
    path.strip_prefix("//depot/")
        .unwrap_or(path)
        .replace('\\', "/")
}

#[derive(Debug)]
pub enum ConflictsError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for ConflictsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for ConflictsError {}

pub struct ConflictWorkspaceContext {
    pub workspace_root: PathBuf,
    pub worktree: String,
    pub pending_path: PathBuf,
}

pub fn run_with_workspace<F>(
    args: &[String],
    requested_root: &Path,
    load_workspace: F,
) -> Result<Value, ConflictsError>
where
    F: FnOnce(&Path, String) -> Result<ConflictWorkspaceContext, String>,
{
    let chunk_view = match args {
        [] => false,
        [flag] if flag == "-l" => true,
        _ => return Err(ConflictsError::Invalid("usage: conflicts [-l]".to_owned())),
    };

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ConflictsError::Failed(error.to_string()))?;
    let repo_root = repository.info().worktree.as_ref().ok_or_else(|| {
        ConflictsError::Failed("conflicts requires a non-bare repository".to_owned())
    })?;
    let workspace_root = repo_root.join(".sd");
    if workspace_root.exists() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ConflictsError::Failed("system clock is before Unix epoch".to_owned()))?
            .as_millis()
            .to_string();
        let context =
            load_workspace(requested_root, timestamp.clone()).map_err(ConflictsError::Failed)?;
        let paths = WorkspacePaths::new(&context.workspace_root);
        let conflict_path = paths.conflicts_path(&context.worktree);
        let (store, existed) = read_conflict_store(&conflict_path)
            .map_err(|error| ConflictsError::Failed(error.to_string()))?;
        if existed {
            let fallback_pending = crate::workspace::default_pending_state(timestamp);
            let (pending, _) = sidecar::read_pending(&context.pending_path, fallback_pending)
                .map_err(|error| ConflictsError::Failed(error.to_string()))?;
            if chunk_view {
                return render_chunk_conflicts(&store.conflicts, &pending).map(Value::Array);
            }
            return store
                .conflicts
                .into_iter()
                .map(|conflict| {
                    let cls = conflict_owners(&pending, &conflict);
                    Ok(json!({
                        "path": conflict.path,
                        "cls": cls,
                        "mineRef": conflict.mine_ref,
                        "otherRef": conflict.other_ref,
                        "base": conflict.base,
                        "mine": conflict.mine,
                        "other": conflict.other,
                    }))
                })
                .collect::<Result<Vec<_>, ConflictsError>>()
                .map(Value::Array);
        }
    }

    if chunk_view {
        return Ok(Value::Array(Vec::new()));
    }

    let mut entries: BTreeMap<String, [Option<Oid>; 3]> = BTreeMap::new();
    for entry in repository
        .list_index_entries()
        .map_err(|error| ConflictsError::Failed(error.to_string()))?
    {
        let side = match entry.stage {
            1..=3 => (entry.stage - 1) as usize,
            _ => continue,
        };
        entries.entry(entry.path).or_default()[side] = Some(entry.oid);
    }

    entries
        .into_iter()
        .map(|(path, sides)| {
            Ok(json!({
                "path": path,
                "cls": [],
                "mineRef": null,
                "otherRef": null,
                "base": read_side(&repository, sides[0])?,
                "mine": read_side(&repository, sides[1])?,
                "other": read_side(&repository, sides[2])?,
            }))
        })
        .collect::<Result<Vec<_>, ConflictsError>>()
        .map(Value::Array)
}

fn render_chunk_conflicts(
    conflicts: &[CarriedConflict],
    pending: &sidecar::PendingState,
) -> Result<Vec<Value>, ConflictsError> {
    let mut records = Vec::new();
    for conflict in conflicts {
        let cls = conflict_owners(pending, conflict);
        let base = decode_conflict_side(conflict.base.as_deref())?;
        let mine = decode_conflict_side(conflict.mine.as_deref())?;
        let other = decode_conflict_side(conflict.other.as_deref())?;
        let chunks = chunks_of(base.as_deref(), mine.as_deref(), other.as_deref())
            .map_err(ConflictsError::Failed)?;
        let mut ordinal = 0;
        for chunk in chunks.chunks {
            let ConflictChunk::Conflict {
                id,
                base,
                mine,
                other,
            } = chunk
            else {
                continue;
            };
            let decision = conflict
                .decisions
                .as_ref()
                .and_then(|decisions| decisions.get(&id));
            let mut record = json!({
                "path": conflict.path,
                "cls": cls,
                "chunk": id,
                "ordinal": ordinal,
                "mineRef": conflict.mine_ref.as_ref().map(|side| side.r#ref.clone()),
                "otherRef": conflict.other_ref.as_ref().map(|side| side.r#ref.clone()),
                "base": base.as_deref().map(encode_base64),
                "mine": mine.as_deref().map(encode_base64),
                "other": other.as_deref().map(encode_base64),
                "advice": [
                    sides_advice(conflict),
                    format!("Resolve with: sd resolve {} -l {} -r mine|other|base.", conflict.path, id),
                ],
                "status": if decision.is_some() { "resolved" } else { "unresolved" },
            });
            if let Some(decision) = decision {
                record["accepted"] = json!(decision.r#ref.clone());
            }
            records.push(record);
            ordinal += 1;
        }
    }
    Ok(records)
}

/// Names the real source of each side, because "mine" and "other" alone do not say where it is.
fn sides_advice(conflict: &CarriedConflict) -> String {
    let source = |side: &Option<SideRef>| {
        side.as_ref().map_or_else(String::new, |side| {
            let commit = side.commit.get(..12).unwrap_or(&side.commit);
            let name = ["refs/remotes/", "refs/heads/"]
                .iter()
                .find_map(|prefix| side.name.strip_prefix(prefix))
                .unwrap_or(&side.name);
            if name == "pending" {
                " (pending edits)".to_owned()
            } else if side.kind == "shelf" {
                format!(" (shelf {name})")
            } else if name == side.commit {
                format!(" (commit {commit})")
            } else {
                format!(" ({} {name}, commit {commit})", side.location)
            }
        })
    };
    format!(
        "Compare mine{}, other{}, and base before resolving {}.",
        source(&conflict.mine_ref),
        source(&conflict.other_ref),
        conflict.path
    )
}

pub(crate) fn conflict_owners(
    pending: &sidecar::PendingState,
    conflict: &CarriedConflict,
) -> Vec<String> {
    let mut owners = Vec::new();
    for (changelist, pending_changelist) in &pending.changelists {
        if pending_changelist
            .files
            .iter()
            .any(|file| depot_to_repo_relative(&file.depot_path) == conflict.path)
        {
            owners.push(changelist.clone());
        }
    }
    if owners.is_empty() {
        conflict.cls.clone()
    } else {
        owners
    }
}

fn decode_conflict_side(encoded: Option<&str>) -> Result<Option<Vec<u8>>, ConflictsError> {
    encoded
        .map(|encoded| {
            crate::sidecar::decode_base64(encoded).map_err(|error| {
                ConflictsError::Failed(format!("invalid carried conflict side encoding: {error}"))
            })
        })
        .transpose()
}

fn read_side(
    repository: &GitRepository,
    oid: Option<Oid>,
) -> Result<Option<String>, ConflictsError> {
    oid.map(|oid| {
        repository
            .read_blob(oid)
            .map(|bytes| encode_base64(&bytes))
            .map_err(|error| ConflictsError::Failed(error.to_string()))
    })
    .transpose()
}

pub(crate) use crate::sidecar::encode_base64;

#[cfg(test)]
mod tests {
    use super::{
        conflict_chunk_id, contains_conflict_marker, read_carried_conflicts, read_carry_journal,
        read_conflict_store, CARRIED_CONFLICTS_VERSION, CARRY_JOURNAL_VERSION,
    };
    use crate::sidecar::SidecarError;
    use crate::test_support::Required;
    use serde_json::{json, Value};
    use std::fs;

    #[test]
    fn contains_conflict_marker_accepts_standard_fence() {
        assert!(contains_conflict_marker(
            b"<<<<<<< mine\nline\n=======\nother\n>>>>>>> other\n"
        ));
    }

    #[test]
    fn contains_conflict_marker_accepts_dynamic_fence_lengths() {
        assert!(contains_conflict_marker(
            b"<<<<<<<< mine\nline\n========\nother\n>>>>>>>> other\n"
        ));
        assert!(contains_conflict_marker(
            b"<<<<<<<<<< mine\nline\n==========\nother\n>>>>>>>>>> other\n"
        ));
    }

    #[test]
    fn contains_conflict_marker_rejects_mismatched_fence_lengths() {
        assert!(!contains_conflict_marker(
            b"<<<<<<<<<< mine\nline\n=======\nother\n>>>>>>> other\n"
        ));
    }

    #[test]
    fn contains_conflict_marker_rejects_separator_prose() {
        assert!(!contains_conflict_marker(
            b"before ======= after\n=======\nprose =======\n"
        ));
    }

    #[test]
    fn contains_conflict_marker_detects_wider_fence_after_shorter_marker_prose() {
        assert!(contains_conflict_marker(
            b"<<<<<<< prose example\ncontext\n<<<<<<<< mine\nours\n========\ntheirs\n>>>>>>>> other\n"
        ));
    }

    #[test]
    fn conflict_chunk_id_matches_golden_hash() {
        assert_eq!(
            conflict_chunk_id(Some(b"ORIG\n"), Some(b"AAA\n"), Some(b"BBB\n")),
            "2aa5a044316fef5200fea83f8712c2fd358fef2d"
        );
    }

    #[test]
    fn conflict_chunk_id_matches_second_golden_hash() {
        assert_eq!(
            conflict_chunk_id(Some(b"ORIG2\n"), Some(b"XXX\n"), Some(b"YYY\n")),
            "60b29b5dd7f80b16c4211c8ea70fddfaa575d105"
        );
    }

    #[test]
    fn conflict_chunk_id_distinguishes_absent_from_present_empty_base() {
        assert_eq!(
            conflict_chunk_id(None, Some(b""), Some(b"X\n")),
            "4430b2b178a12abdd13d905b531c0d31f0179b41"
        );
        assert_eq!(
            conflict_chunk_id(Some(b""), Some(b""), Some(b"X\n")),
            "4d1f89ba0f5bb0d09e4b60cc8fd008d3c143652f"
        );
    }

    fn canonical_record_without_origin() -> Value {
        json!({
            "path": "tracked.txt",
            "cls": ["default"],
            "base": "YmFzZQo=",
            "mine": "bWluZQo=",
            "other": "b3RoZXIK",
            "baseMode": "100644",
            "mineMode": "100755",
            "otherMode": "100644",
            "mineRef": {
                "ref": "refs/heads/main",
                "name": "main",
                "kind": "branch",
                "location": "local",
                "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "otherRef": {
                "ref": "refs/heads/topic",
                "name": "topic",
                "kind": "branch",
                "location": "local",
                "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            },
            "createdAt": "2026-09-29T00:00:00.000Z",
            "futureRecordField": {"retained": true}
        })
    }

    #[test]
    fn accepts_canonical_v3_store_without_origin_and_round_trips_unknown_fields() {
        let root =
            std::env::temp_dir().join(format!("soda-canonical-conflicts-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create canonical conflict directory");
        let path = root.join("conflicts.json");
        let input = json!({
            "version": 3,
            "futureStoreField": "retained",
            "conflicts": [canonical_record_without_origin()]
        });
        fs::write(
            &path,
            serde_json::to_vec(&input).required("serialize canonical conflict store"),
        )
        .required("write canonical conflict store");

        let (store, existed) = read_conflict_store(&path).required("read canonical conflict store");
        assert!(existed);
        assert_eq!(
            serde_json::to_value(store).required("serialize canonical conflict store"),
            input
        );

        fs::remove_dir_all(&root).required("remove canonical conflict directory");
    }

    #[test]
    fn refuses_a_record_from_an_older_version_without_changing_the_file() {
        let root =
            std::env::temp_dir().join(format!("soda-old-conflicts-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create old conflict directory");
        let path = root.join("conflicts.json");
        let old = json!({"version": 3, "conflicts": [{
            "path": "a.txt", "cls": ["default"], "base": null, "left": "YQ==", "right": "Yg==",
            "createdAt": "2026-09-30T00:00:00.000Z"
        }]});
        fs::write(&path, old.to_string()).required("write old conflict store");
        let error = read_conflict_store(&path).expect_err("an old record must be refused");
        let message = std::error::Error::source(&error)
            .map_or_else(|| error.to_string(), |source| format!("{error} {source}"));
        assert!(
            message.contains("An older sd version wrote it"),
            "{message}"
        );
        let bytes = fs::read_to_string(&path).required("read old conflict store");
        assert_eq!(bytes, old.to_string());
        fs::remove_dir_all(&root).required("remove old conflict directory");
    }

    #[test]
    fn rejects_mixed_malformed_canonical_store_without_legacy_classification() {
        let root =
            std::env::temp_dir().join(format!("soda-mixed-conflicts-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create mixed conflict directory");
        let path = root.join("conflicts.json");
        let valid = canonical_record_without_origin();
        let mut malformed = valid.clone();
        malformed
            .as_object_mut()
            .required("canonical conflict object")
            .remove("cls");
        let input = json!({
            "version": 3,
            "conflicts": [valid, malformed]
        });
        fs::write(
            &path,
            serde_json::to_vec(&input).required("serialize mixed conflict store"),
        )
        .required("write mixed conflict store");

        let error = read_conflict_store(&path).expect_err("malformed canonical store must fail");
        let message = error.to_string();
        assert!(message.contains("conflicts[1].cls must be an array"));

        fs::remove_dir_all(&root).required("remove mixed conflict directory");
    }

    #[test]
    fn preserves_typescript_carried_conflict_identity_and_mode_on_roundtrip() {
        let canonical = json!({
            "path": "tracked.txt",
            "cls": ["default"],
            "base": "YmFzZQo=",
            "mine": "bWluZQo=",
            "other": "b3RoZXIK",
            "baseMode": "100644",
            "mineMode": "100755",
            "otherMode": "100644",
            "materialized": "PDw8PDw8PCA=",
            "viewFlushed": true,
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "branch-divergence",
            "mineRef": {
                "ref": "default",
                "name": "stream default",
                "kind": "stream",
                "location": "local",
                "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "otherRef": {
                "ref": "origin/main",
                "name": "origin/main",
                "kind": "remote-branch",
                "location": "remote",
                "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            },
            "tripleHash": "triple"
        });
        let record: super::CarriedConflict =
            serde_json::from_value(canonical.clone()).required("read TypeScript conflict");
        let saved = serde_json::to_value(record).required("serialize conflict without data loss");
        for key in [
            "cls",
            "createdAt",
            "origin",
            "mineRef",
            "otherRef",
            "baseMode",
            "mineMode",
            "otherMode",
        ] {
            assert_eq!(
                saved[key], canonical[key],
                "{key} changed across Rust read/write"
            );
        }
    }

    #[test]
    fn reads_typescript_side_ref_object_without_mode_fields() {
        let canonical = json!({
            "path": "tracked.txt",
            "base": null,
            "mine": "bWluZQo=",
            "other": "b3RoZXIK",
            "mineRef": {
                "ref": "default",
                "name": "stream default",
                "kind": "stream",
                "location": "local",
                "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            }
        });
        let record: super::CarriedConflict =
            serde_json::from_value(canonical.clone()).required("read TypeScript side identity");
        assert_eq!(
            serde_json::to_value(record).required("write side identity")["mineRef"],
            canonical["mineRef"]
        );
    }

    #[test]
    fn retains_carried_conflict_ownership_and_origin_metadata() {
        let input = json!({
            "path": "tracked.txt",
            "cls": ["default", "feature"],
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "branch-divergence",
            "base": null,
            "mine": "bWluZQo=",
            "other": "b3RoZXIK"
        });
        let record: super::CarriedConflict =
            serde_json::from_value(input.clone()).required("read conflict metadata");
        let saved = serde_json::to_value(record).required("save conflict metadata");
        for key in ["cls", "createdAt", "origin"] {
            assert_eq!(
                saved[key], input[key],
                "{key} must survive resolution writes"
            );
        }
    }

    #[test]
    fn carried_conflict_reader_defaults_and_fails_loudly() {
        let root =
            std::env::temp_dir().join(format!("soda-carried-conflicts-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create carried conflict reader directory");
        let path = root.join("conflicts.json");

        assert!(read_carried_conflicts(&path)
            .required("read absent carried conflict store")
            .is_empty());

        fs::write(&path, b"{").required("write corrupt carried conflict store");
        assert!(matches!(
            read_carried_conflicts(&path),
            Err(SidecarError::Parse { .. })
        ));

        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "version": CARRIED_CONFLICTS_VERSION + 1,
                "conflicts": [],
            }))
            .required("serialize unsupported carried conflict store"),
        )
        .required("write unsupported carried conflict store");
        assert!(matches!(
            read_carried_conflicts(&path),
            Err(SidecarError::UnsupportedVersion {
                expected,
                found,
                ..
            }) if expected == CARRIED_CONFLICTS_VERSION
                && found == CARRIED_CONFLICTS_VERSION + 1
        ));

        fs::remove_dir_all(&root).required("remove carried conflict reader directory");
    }

    #[test]
    fn carry_journal_reader_is_strict_and_distinguishes_absent() {
        let root =
            std::env::temp_dir().join(format!("soda-carry-journal-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create carry journal reader directory");
        let path = root.join("carry-journal.json");

        assert!(read_carry_journal(&path)
            .required("read absent carry journal")
            .is_none());

        fs::write(&path, b"{").required("write corrupt carry journal");
        assert!(matches!(
            read_carry_journal(&path),
            Err(SidecarError::Parse { .. })
        ));

        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "version": CARRY_JOURNAL_VERSION + 1,
                "files": [],
            }))
            .required("serialize unsupported carry journal"),
        )
        .required("write unsupported carry journal");
        assert!(matches!(
            read_carry_journal(&path),
            Err(SidecarError::UnsupportedVersion {
                expected,
                found,
                ..
            }) if expected == CARRY_JOURNAL_VERSION
                && found == CARRY_JOURNAL_VERSION + 1
        ));

        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "version": CARRY_JOURNAL_VERSION,
                "files": [{
                    "repoRel": "src/main.rs",
                    "cls": ["default"],
                    "action": "edit",
                    "base": null,
                    "mine": null,
                }],
            }))
            .required("serialize valid carry journal"),
        )
        .required("write valid carry journal");
        assert_eq!(
            read_carry_journal(&path)
                .required("read valid carry journal")
                .required("valid carry journal is present")
                .files
                .len(),
            1
        );

        fs::remove_dir_all(&root).required("remove carry journal reader directory");
    }

    #[test]
    fn chunk_view_reports_resolved_side_selection() {
        let id = "2aa5a044316fef5200fea83f8712c2fd358fef2d".to_owned();
        let conflict = super::CarriedConflict {
            path: "conf.txt".to_owned(),
            mine_ref: None,
            other_ref: None,
            cls: vec!["default".to_owned()],
            base: Some("T1JJRwo=".to_owned()),
            mine: Some("QUFBCg==".to_owned()),
            other: Some("QkJCCg==".to_owned()),
            base_mode: None,
            mine_mode: None,
            other_mode: None,
            materialized: None,
            view_flushed: None,
            created_at: "test".to_owned(),
            origin: None,
            triple_hash: None,
            decisions: Some(std::collections::BTreeMap::from([(
                id,
                super::ChunkDecision {
                    kind: "take-ref".to_owned(),
                    r#ref: "other".to_owned(),
                },
            )])),
            extra: std::collections::BTreeMap::new(),
        };
        let pending = crate::workspace::default_pending_state("test");
        let records =
            super::render_chunk_conflicts(&[conflict], &pending).required("render conflict chunks");

        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0]["chunk"],
            "2aa5a044316fef5200fea83f8712c2fd358fef2d"
        );
        assert_eq!(records[0]["mine"], "QUFBCg==");
        assert_eq!(records[0]["other"], "QkJCCg==");
        assert_eq!(records[0]["status"], "resolved");
        assert_eq!(records[0]["accepted"], "other");
    }
}
