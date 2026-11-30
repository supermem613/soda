use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

use crate::git_engine::GitRepository;
use crate::review_conflict_chunks::{chunks_of, ConflictChunk};
use crate::sidecar::{self, SidecarError};
use crate::workspace_init::cli_workspace;
use crate::workspace_paths::WorkspacePaths;

pub const CARRIED_CONFLICTS_VERSION: u32 = 3;
pub const CARRY_JOURNAL_VERSION: u32 = 1;

pub(crate) fn contains_conflict_marker(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut phase = 0;
    for line in bytes.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        match phase {
            0 if line.starts_with(b"<<<<<<<") => phase = 1,
            1 if line == b"=======" => phase = 2,
            2 if line.starts_with(b">>>>>>>") => return true,
            _ => {}
        }
    }
    false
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
    pub current: bool,
    pub commit: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CarriedConflict {
    pub path: String,
    #[serde(rename = "currentRef", skip_serializing_if = "Option::is_none")]
    pub current_ref: Option<SideRef>,
    #[serde(rename = "otherRef", skip_serializing_if = "Option::is_none")]
    pub other_ref: Option<SideRef>,
    #[serde(default)]
    pub cls: Vec<String>,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    #[serde(rename = "baseMode", skip_serializing_if = "Option::is_none")]
    pub base_mode: Option<String>,
    #[serde(rename = "oursMode", skip_serializing_if = "Option::is_none")]
    pub ours_mode: Option<String>,
    #[serde(rename = "theirsMode", skip_serializing_if = "Option::is_none")]
    pub theirs_mode: Option<String>,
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

#[derive(Debug, Clone)]
struct LegacyConflictSelection {
    path: String,
    current_ref: Option<String>,
    other_ref: Option<String>,
    base: Option<String>,
    ours: Option<String>,
    theirs: Option<String>,
    base_mode: Option<i32>,
    ours_mode: Option<i32>,
    theirs_mode: Option<i32>,
    materialized: Option<String>,
    view_flushed: Option<bool>,
    #[allow(dead_code)]
    marker_bytes: Option<String>,
    triple_hash: Option<String>,
    #[allow(dead_code)]
    known_placeholder: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChunkDecision {
    pub kind: String,
    #[serde(rename = "ref")]
    pub r#ref: String,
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
    pub ours: Option<String>,
}

pub fn read_carried_conflicts(path: &Path) -> Result<Vec<CarriedConflict>, SidecarError> {
    let (store, _) = read_conflict_store(path)?;
    Ok(store.conflicts)
}

pub fn conflict_chunk_id(
    base: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> String {
    let mut digest = Sha1::new();
    for side in [base, ours, theirs] {
        match side {
            Some(bytes) => {
                digest.update([1]);
                digest.update(bytes);
            }
            None => digest.update([0]),
        }
        digest.update([0]);
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
    validate_raw_conflict_store(path, &raw, false)?;
    let store = sidecar::parse_json_value(path, &raw)?;
    Ok((store, existed))
}

pub(crate) fn has_legacy_conflict_records(path: &Path) -> Result<bool, SidecarError> {
    let (raw, existed) = sidecar::read_json_strict(path, Value::Null)?;
    if !existed {
        return Ok(false);
    }
    let store = object(path, &raw, "conflict store")?;
    let version = store
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| schema_error(path, "conflict store version must be an integer"))?;
    if version != CONFLICTS_VERSION as u64 {
        if version <= u32::MAX as u64 {
            return Err(SidecarError::UnsupportedVersion {
                path: path.to_path_buf(),
                expected: CONFLICTS_VERSION,
                found: version as u32,
            });
        }
        return Err(schema_error(
            path,
            "conflict store version is outside the supported integer range",
        ));
    }
    let records = store
        .get("conflicts")
        .and_then(Value::as_array)
        .ok_or_else(|| schema_error(path, "conflicts must be an array"))?;
    let mut paths = BTreeSet::new();
    let mut has_legacy = false;
    for (index, value) in records.iter().enumerate() {
        let record_path = format!("conflicts[{index}]");
        let record = object(path, value, &record_path)?;
        let record_file = required_string(path, record, "path")?;
        if !paths.insert(record_file.to_owned()) {
            return Err(legacy_error(path, &record_path, "duplicate conflict path"));
        }
        if is_legacy_record(record) {
            validate_repo_relative_path(path, &record_path, record_file)?;
            let _ = parse_legacy_selection(path, &record_path, record)?;
            has_legacy = true;
        }
    }
    validate_raw_conflict_store(path, &raw, true)?;
    Ok(has_legacy)
}

pub(crate) fn migrate_legacy_conflict_store_for_doctor(
    path: &Path,
    timestamp: &str,
) -> Result<bool, SidecarError> {
    let (raw, existed) = sidecar::read_json_strict(path, Value::Null)?;
    if !existed {
        return Ok(false);
    }
    if !has_legacy_conflict_records(path)? {
        return Ok(false);
    }
    let store = object(path, &raw, "conflict store")?;
    let records = store
        .get("conflicts")
        .and_then(Value::as_array)
        .ok_or_else(|| schema_error(path, "conflicts must be an array"))?;
    let mut migrated_records = Vec::with_capacity(records.len());
    for (index, value) in records.iter().enumerate() {
        let record_path = format!("conflicts[{index}]");
        let record = object(path, value, &record_path)?;
        if is_legacy_record(record) {
            let selection = parse_legacy_selection(path, &record_path, record)?;
            let current_ref = selection.current_ref.map(|name| SideRef {
                r#ref: name.clone(),
                name,
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: true,
                commit: String::new(),
                extra: BTreeMap::new(),
            });
            let other_ref = selection.other_ref.map(|name| SideRef {
                r#ref: name.clone(),
                name,
                kind: "branch".to_owned(),
                location: "local".to_owned(),
                current: false,
                commit: String::new(),
                extra: BTreeMap::new(),
            });
            let base_mode = mode_from_git(selection.base_mode)
                .map_err(|reason| legacy_error(path, &record_path, reason))?;
            let ours_mode = mode_from_git(selection.ours_mode)
                .map_err(|reason| legacy_error(path, &record_path, reason))?;
            let theirs_mode = mode_from_git(selection.theirs_mode)
                .map_err(|reason| legacy_error(path, &record_path, reason))?;
            let canonical = CarriedConflict {
                path: selection.path.replace('\\', "/"),
                current_ref,
                other_ref,
                cls: vec!["default".to_owned()],
                base: selection.base,
                ours: selection.ours,
                theirs: selection.theirs,
                base_mode,
                ours_mode,
                theirs_mode,
                materialized: selection.materialized,
                view_flushed: selection.view_flushed,
                created_at: timestamp.to_owned(),
                origin: None,
                triple_hash: selection.triple_hash,
                decisions: None,
                extra: BTreeMap::new(),
            };
            migrated_records.push(serde_json::to_value(canonical).map_err(|source| {
                SidecarError::Write {
                    path: path.to_path_buf(),
                    source: Box::new(source),
                }
            })?);
        } else {
            migrated_records.push(value.clone());
        }
    }
    let mut updated = raw.clone();
    if let Some(object) = updated.as_object_mut() {
        object.insert("conflicts".to_owned(), Value::Array(migrated_records));
    }
    validate_raw_conflict_store(path, &updated, false)?;
    sidecar::write_json_atomic(path, &updated)?;
    Ok(true)
}

fn is_legacy_record(record: &serde_json::Map<String, Value>) -> bool {
    let has_canonical_metadata = record.contains_key("cls")
        || record.contains_key("createdAt")
        || record.contains_key("origin");
    !has_canonical_metadata
        || record.get("currentRef").is_some_and(Value::is_string)
        || record.get("otherRef").is_some_and(Value::is_string)
        || ["baseMode", "oursMode", "theirsMode"]
            .iter()
            .any(|field| record.get(*field).is_some_and(Value::is_number))
        || record.contains_key("markerBytes")
}

fn validate_repo_relative_path(
    path: &Path,
    record_path: &str,
    value: &str,
) -> Result<(), SidecarError> {
    let normalized = value.replace('\\', "/");
    if value.is_empty()
        || value.contains('\0')
        || Path::new(value).is_absolute()
        || normalized
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(legacy_error(
            path,
            record_path,
            "path must be repository-relative without parent traversal",
        ));
    }
    Ok(())
}

fn parse_legacy_selection(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
) -> Result<LegacyConflictSelection, SidecarError> {
    if record.contains_key("cls")
        || record.contains_key("createdAt")
        || record.contains_key("origin")
    {
        return Err(legacy_error(
            path,
            record_path,
            "record mixes legacy fields with canonical metadata",
        ));
    }
    let path_value = required_string(path, record, "path")?.to_owned();
    let base = legacy_nullable_string(path, record_path, record, "base")?;
    let ours = legacy_nullable_string(path, record_path, record, "ours")?;
    let theirs = legacy_nullable_string(path, record_path, record, "theirs")?;
    let current_ref = legacy_optional_ref(path, record_path, record, "currentRef")?;
    let other_ref = legacy_optional_ref(path, record_path, record, "otherRef")?;
    if current_ref.is_some() && current_ref == other_ref {
        return Err(legacy_error(
            path,
            record_path,
            "currentRef and otherRef must identify different sides",
        ));
    }
    let base_mode = legacy_optional_mode(path, record_path, record, "baseMode")?;
    let ours_mode = legacy_optional_mode(path, record_path, record, "oursMode")?;
    let theirs_mode = legacy_optional_mode(path, record_path, record, "theirsMode")?;
    let materialized = legacy_optional_encoded(path, record_path, record, "materialized")?;
    let marker_bytes = legacy_optional_encoded(path, record_path, record, "markerBytes")?;
    let view_flushed = legacy_optional_bool(path, record_path, record, "viewFlushed")?;
    let triple_hash = legacy_optional_string(path, record_path, record, "tripleHash")?;
    if let Some(decisions) = record.get("decisions") {
        let decisions = decisions
            .as_object()
            .ok_or_else(|| legacy_error(path, record_path, "decisions must be an object"))?;
        for (chunk_id, decision) in decisions {
            let decision = decision.as_object().ok_or_else(|| {
                legacy_error(
                    path,
                    record_path,
                    format!("decisions.{chunk_id} must be an object"),
                )
            })?;
            if decision.get("kind") != Some(&Value::String("take-ref".to_owned()))
                || !matches!(
                    decision.get("ref").and_then(Value::as_str),
                    Some("base" | "ours" | "theirs")
                )
            {
                return Err(legacy_error(
                    path,
                    record_path,
                    format!("decisions.{chunk_id} is invalid"),
                ));
            }
        }
    }
    let known_placeholder = base.is_none()
        && ours.is_none()
        && theirs.is_none()
        && current_ref.is_none()
        && other_ref.is_none()
        && base_mode.is_none()
        && ours_mode.is_none()
        && theirs_mode.is_none();
    Ok(LegacyConflictSelection {
        path: path_value,
        current_ref,
        other_ref,
        base,
        ours,
        theirs,
        base_mode,
        ours_mode,
        theirs_mode,
        materialized,
        view_flushed,
        marker_bytes,
        triple_hash,
        known_placeholder,
    })
}

fn legacy_nullable_string(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<String>, SidecarError> {
    match record.get(field) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(legacy_error(
            path,
            record_path,
            format!("{field} must be a base64 string or null"),
        )),
        None => Err(legacy_error(
            path,
            record_path,
            format!("{field} must be present as a base64 string or null"),
        )),
    }
}

fn legacy_optional_ref(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<String>, SidecarError> {
    let Some(value) = record.get(field) else {
        return Ok(None);
    };
    let value = value.as_str().ok_or_else(|| {
        legacy_error(
            path,
            record_path,
            format!("{field} must be a string when present"),
        )
    })?;
    if value.is_empty() {
        return Err(legacy_error(
            path,
            record_path,
            format!("{field} must not be empty"),
        ));
    }
    Ok(Some(value.to_owned()))
}

fn legacy_optional_mode(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<i32>, SidecarError> {
    let Some(value) = record.get(field) else {
        return Ok(None);
    };
    let value = value.as_i64().ok_or_else(|| {
        legacy_error(
            path,
            record_path,
            format!("{field} must be a decimal integer"),
        )
    })?;
    let value = i32::try_from(value).map_err(|_| {
        legacy_error(
            path,
            record_path,
            format!("{field} is outside the Git mode range"),
        )
    })?;
    mode_from_git(Some(value)).map_err(|reason| legacy_error(path, record_path, reason))?;
    Ok(Some(value))
}

fn legacy_optional_encoded(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<String>, SidecarError> {
    match record.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(legacy_error(
            path,
            record_path,
            format!("{field} must be a base64 string or null"),
        )),
    }
}

fn legacy_optional_bool(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<bool>, SidecarError> {
    match record.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(legacy_error(
            path,
            record_path,
            format!("{field} must be a boolean or null"),
        )),
    }
}

fn legacy_optional_string(
    path: &Path,
    record_path: &str,
    record: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<String>, SidecarError> {
    match record.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(legacy_error(
            path,
            record_path,
            format!("{field} must be a string or null"),
        )),
    }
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
    validate_raw_conflict_store(path, &raw, false)?;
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

fn legacy_error(path: &Path, record_path: &str, message: impl Into<String>) -> SidecarError {
    schema_error(
        path,
        format!(
            "legacy Rust v3 conflict record at {record_path}: {}",
            message.into()
        ),
    )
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
    if !matches!(kind, "stream" | "remote-branch" | "branch" | "commit") {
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
    if !side.get("current").is_some_and(Value::is_boolean) {
        return Err(schema_error(
            path,
            format!("{field}.current must be a boolean"),
        ));
    }
    required_string(path, side, "commit")?;
    Ok(())
}

fn is_known_old_placeholder(record: &serde_json::Map<String, Value>) -> bool {
    record.len() == 4
        && record.get("path").and_then(Value::as_str).is_some()
        && record.get("base").is_some_and(Value::is_null)
        && record.get("ours").is_some_and(Value::is_null)
        && record.get("theirs").is_some_and(Value::is_null)
}

fn validate_raw_conflict_store(
    path: &Path,
    raw: &Value,
    validated_legacy: bool,
) -> Result<(), SidecarError> {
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
        if validated_legacy && is_legacy_record(record) {
            continue;
        }
        let legacy = record.get("currentRef").is_some_and(Value::is_string)
            || record.get("otherRef").is_some_and(Value::is_string)
            || ["baseMode", "oursMode", "theirsMode"]
                .iter()
                .any(|field| record.get(*field).is_some_and(Value::is_number))
            || record.contains_key("markerBytes")
            || is_known_old_placeholder(record);
        if legacy {
            return Err(legacy_error(
                path,
                &record_path,
                "record uses the pre-canonical Rust v3 shape; run `sd doctor fix` to migrate it before retrying",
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
        required_nullable_string(path, record, "ours")?;
        required_nullable_string(path, record, "theirs")?;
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
        for field in ["currentRef", "otherRef"] {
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
        for field in ["baseMode", "oursMode", "theirsMode"] {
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
                        Some("base" | "ours" | "theirs")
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

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, ConflictsError> {
    let chunk_view = match args {
        [] => false,
        [flag] if flag == "-c" => true,
        _ => return Err(ConflictsError::Invalid("usage: conflicts".to_owned())),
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
        let context = cli_workspace(requested_root, timestamp.clone())
            .map_err(|error| ConflictsError::Failed(error.to_string()))?;
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let conflict_path = paths.conflicts_path(&context.worktree);
        let (store, existed) = read_conflict_store(&conflict_path)
            .map_err(|error| ConflictsError::Failed(error.to_string()))?;
        if existed {
            let fallback_pending = crate::workspace::default_pending_state(timestamp);
            let (pending, _) =
                sidecar::read_pending(&context.store.pending_path(), fallback_pending)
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
                        "currentRef": conflict.current_ref,
                        "otherRef": conflict.other_ref,
                        "base": conflict.base,
                        "ours": conflict.ours,
                        "theirs": conflict.theirs,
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
                "currentRef": null,
                "otherRef": null,
                "base": read_side(&repository, sides[0])?,
                "ours": read_side(&repository, sides[1])?,
                "theirs": read_side(&repository, sides[2])?,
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
        let ours = decode_conflict_side(conflict.ours.as_deref())?;
        let theirs = decode_conflict_side(conflict.theirs.as_deref())?;
        let chunks = chunks_of(base.as_deref(), ours.as_deref(), theirs.as_deref())
            .map_err(ConflictsError::Failed)?;
        let mut ordinal = 0;
        for chunk in chunks.chunks {
            let ConflictChunk::Conflict {
                id,
                base,
                ours,
                theirs,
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
                "currentRef": conflict.current_ref.as_ref().map(|side| side.r#ref.clone()),
                "otherRef": conflict.other_ref.as_ref().map(|side| side.r#ref.clone()),
                "base": base.as_deref().map(encode_base64),
                "ours": ours.as_deref().map(encode_base64),
                "theirs": theirs.as_deref().map(encode_base64),
                "current": ours.as_deref().map(encode_base64),
                "incoming": theirs.as_deref().map(encode_base64),
                "advice": [
                    format!("Inspect current, incoming, and base before resolving {}.", conflict.path),
                    format!("Resolve with: sd resolve {} -c {} -u|-i|-b.", conflict.path, id),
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
            crate::resolution_cache::decode_base64(encoded).map_err(|error| {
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

pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);

    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(*chunk.get(1).unwrap_or(&0));
        let third = u32::from(*chunk.get(2).unwrap_or(&0));
        let value = (first << 16) | (second << 8) | third;

        encoded.push(ALPHABET[((value >> 18) & 0x3f) as usize] as char);
        encoded.push(ALPHABET[((value >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            encoded.push(ALPHABET[((value >> 6) & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
        if chunk.len() > 2 {
            encoded.push(ALPHABET[(value & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
    }

    encoded
}

#[cfg(test)]
mod tests {
    use super::{
        conflict_chunk_id, has_legacy_conflict_records, migrate_legacy_conflict_store_for_doctor,
        read_carried_conflicts, read_carry_journal, read_conflict_store, CARRIED_CONFLICTS_VERSION,
        CARRY_JOURNAL_VERSION,
    };
    use crate::sidecar::SidecarError;
    use crate::test_support::Required;
    use serde_json::{json, Value};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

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
            "ours": "b3Vycwo=",
            "theirs": "dGhlaXJzCg==",
            "baseMode": "100644",
            "oursMode": "100755",
            "theirsMode": "100644",
            "currentRef": {
                "ref": "refs/heads/main",
                "name": "main",
                "kind": "branch",
                "location": "local",
                "current": true,
                "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "otherRef": {
                "ref": "refs/heads/topic",
                "name": "topic",
                "kind": "branch",
                "location": "local",
                "current": false,
                "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            },
            "createdAt": "2026-09-29T00:00:00.000Z",
            "futureRecordField": {"retained": true}
        })
    }

    #[test]
    fn accepts_canonical_v3_store_without_origin_and_round_trips_unknown_fields() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-canonical-conflicts-{unique}"));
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
    fn refuses_old_rust_v3_store_with_explicit_legacy_diagnostic_without_mutation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-conflicts-{unique}"));
        fs::create_dir_all(&root).required("create legacy conflict directory");
        let path = root.join("conflicts.json");
        let input = json!({
            "version": 3,
            "conflicts": [{
                "path": "tracked.txt",
                "currentRef": "main",
                "otherRef": "topic",
                "base": null,
                "ours": null,
                "theirs": null,
                "baseMode": 33188,
                "oursMode": 33261,
                "theirsMode": 33188,
                "markerBytes": "bGVnYWN5"
            }]
        });
        fs::write(
            &path,
            serde_json::to_vec(&input).required("serialize legacy conflict store"),
        )
        .required("write legacy conflict store");
        let before = fs::read(&path).required("read legacy conflict store before refusal");

        let error = read_conflict_store(&path).expect_err("legacy conflict store must be refused");
        let message = error.to_string();
        assert!(message.contains("legacy Rust v3 conflict record"));
        assert!(message.contains("conflicts[0]"));
        assert_eq!(
            fs::read(&path).required("read legacy conflict store after refusal"),
            before
        );

        fs::remove_dir_all(&root).required("remove legacy conflict directory");
    }

    #[test]
    fn decodes_old_rust_v3_target_without_filling_metadata_and_preserves_raw_store() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-target-{unique}"));
        fs::create_dir_all(&root).required("create legacy target directory");
        let path = root.join("conflicts.json");
        let input = json!({
            "version": 3,
            "futureStoreField": {"retained": true},
            "conflicts": [{
                "path": "tracked.txt",
                "currentRef": "refs/heads/main",
                "otherRef": "refs/heads/topic",
                "base": "YmFzZQo=",
                "ours": "b3Vycwo=",
                "theirs": "dGhlaXJzCg==",
                "baseMode": 33188,
                "oursMode": 33261,
                "theirsMode": 33188,
                "markerBytes": "bWFya2Vycwo=",
                "unknownRecordField": ["retained"]
            }, {
                "path": "survivor.txt",
                "cls": ["default"],
                "base": null,
                "ours": "c3Vydml2b3IK",
                "theirs": null,
                "createdAt": "2026-09-29T00:00:00.000Z",
                "futureRecordField": {"retained": true}
            }]
        });
        fs::write(
            &path,
            serde_json::to_vec(&input).required("serialize legacy target store"),
        )
        .required("write legacy target store");

        let error = read_conflict_store(&path).expect_err("normal read must reject legacy store");
        assert!(error.to_string().contains("sd doctor fix"));
        assert_eq!(
            fs::read(&path).required("read legacy target bytes"),
            serde_json::to_vec(&input).required("serialize legacy target bytes")
        );

        assert!(has_legacy_conflict_records(&path).required("detect legacy records"));
        assert!(
            migrate_legacy_conflict_store_for_doctor(&path, "2026-09-30T00:00:00.000Z")
                .required("doctor migrates legacy conflict store")
        );
        let (migrated, existed) =
            read_conflict_store(&path).required("read migrated canonical conflict store");
        assert!(existed);
        assert_eq!(migrated.conflicts.len(), 2);
        assert_eq!(migrated.conflicts[0].path, "tracked.txt");
        assert_eq!(migrated.conflicts[0].ours_mode.as_deref(), Some("100755"));
        assert_eq!(migrated.conflicts[0].origin, None);
        assert_eq!(migrated.conflicts[1].path, "survivor.txt");

        fs::remove_dir_all(&root).required("remove legacy target directory");
    }

    #[test]
    fn rejects_malformed_canonical_survivor_before_legacy_resolution() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-legacy-survivor-{unique}"));
        fs::create_dir_all(&root).required("create legacy survivor directory");
        let path = root.join("conflicts.json");
        let input = json!({
            "version": 3,
            "conflicts": [{
                "path": "tracked.txt",
                "currentRef": "refs/heads/main",
                "base": null,
                "ours": "b3Vycwo=",
                "theirs": "dGhlaXJzCg=="
            }, {
                "path": "survivor.txt",
                "cls": ["default"],
                "base": null,
                "ours": "c3Vydml2b3IK",
                "theirs": null
            }]
        });
        let before = serde_json::to_vec(&input).required("serialize legacy survivor");
        fs::write(&path, &before).required("write legacy survivor");

        let error = has_legacy_conflict_records(&path)
            .expect_err("malformed survivor must block legacy detection");
        assert!(error.to_string().contains("createdAt must be a string"));
        assert_eq!(fs::read(&path).required("read rejected store"), before);
        fs::remove_dir_all(&root).required("remove legacy survivor directory");
    }

    #[test]
    fn refuses_hybrid_legacy_target_before_any_store_mutation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-hybrid-target-{unique}"));
        fs::create_dir_all(&root).required("create hybrid target directory");
        let path = root.join("conflicts.json");
        let input = json!({
            "version": 3,
            "conflicts": [{
                "path": "tracked.txt",
                "currentRef": {
                    "ref": "refs/heads/main"
                },
                "otherRef": "refs/heads/topic",
                "base": null,
                "ours": null,
                "theirs": null,
                "baseMode": 33188
            }]
        });
        let before = serde_json::to_vec(&input).required("serialize hybrid target");
        fs::write(&path, &before).required("write hybrid target");
        let error = has_legacy_conflict_records(&path).expect_err("hybrid legacy target must fail");
        assert!(error.to_string().contains("currentRef must be a string"));
        assert_eq!(
            fs::read(&path).required("read hybrid target after refusal"),
            before
        );
        fs::remove_dir_all(&root).required("remove hybrid target directory");
    }

    #[test]
    fn rejects_mixed_malformed_canonical_store_without_legacy_classification() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-mixed-conflicts-{unique}"));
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
            "ours": "b3Vycwo=",
            "theirs": "dGhlaXJzCg==",
            "baseMode": "100644",
            "oursMode": "100755",
            "theirsMode": "100644",
            "materialized": "PDw8PDw8PCA=",
            "viewFlushed": true,
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "branch-divergence",
            "currentRef": {
                "ref": "default",
                "name": "stream default",
                "kind": "stream",
                "location": "local",
                "current": true,
                "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "otherRef": {
                "ref": "origin/main",
                "name": "origin/main",
                "kind": "remote-branch",
                "location": "remote",
                "current": false,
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
            "currentRef",
            "otherRef",
            "baseMode",
            "oursMode",
            "theirsMode",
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
            "ours": "b3Vycwo=",
            "theirs": "dGhlaXJzCg==",
            "currentRef": {
                "ref": "default",
                "name": "stream default",
                "kind": "stream",
                "location": "local",
                "current": true,
                "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            }
        });
        let record: super::CarriedConflict =
            serde_json::from_value(canonical.clone()).required("read TypeScript side identity");
        assert_eq!(
            serde_json::to_value(record).required("write side identity")["currentRef"],
            canonical["currentRef"]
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
            "ours": "b3Vycwo=",
            "theirs": "dGhlaXJzCg=="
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
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-carried-conflicts-{unique}"));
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
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-carry-journal-{unique}"));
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
                    "ours": null,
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
            current_ref: None,
            other_ref: None,
            cls: vec!["default".to_owned()],
            base: Some("T1JJRwo=".to_owned()),
            ours: Some("QUFBCg==".to_owned()),
            theirs: Some("QkJCCg==".to_owned()),
            base_mode: None,
            ours_mode: None,
            theirs_mode: None,
            materialized: None,
            view_flushed: None,
            created_at: "test".to_owned(),
            origin: None,
            triple_hash: None,
            decisions: Some(std::collections::BTreeMap::from([(
                id,
                super::ChunkDecision {
                    kind: "take-ref".to_owned(),
                    r#ref: "theirs".to_owned(),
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
        assert_eq!(records[0]["current"], "QUFBCg==");
        assert_eq!(records[0]["incoming"], "QkJCCg==");
        assert_eq!(records[0]["status"], "resolved");
        assert_eq!(records[0]["accepted"], "theirs");
    }
}
