use indexmap::IndexMap;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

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

pub(crate) fn decode_base64(encoded: &str) -> Result<Vec<u8>, String> {
    if !encoded.len().is_multiple_of(4) {
        return Err("length is not a multiple of four".to_owned());
    }
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(encoded.len() / 4 * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    for (index, chunk) in chunks.iter().enumerate() {
        let values = [
            base64_value(chunk[0])?,
            base64_value(chunk[1])?,
            base64_value(chunk[2])?,
            base64_value(chunk[3])?,
        ];
        if values[0] == 64 || values[1] == 64 {
            return Err("padding is not allowed in the first two positions".to_owned());
        }
        if values[2] == 64 && values[3] != 64 {
            return Err("padding must occupy the final two positions".to_owned());
        }
        if (values[2] == 64 || values[3] == 64) && index + 1 != bytes.len() / 4 {
            return Err("padding is only allowed in the final group".to_owned());
        }
        decoded.push((values[0] << 2) | (values[1] >> 4));
        if values[2] != 64 {
            decoded.push((values[1] << 4) | (values[2] >> 2));
        }
        if values[3] != 64 {
            decoded.push((values[2] << 6) | values[3]);
        }
    }
    Ok(decoded)
}

fn base64_value(value: u8) -> Result<u8, String> {
    match value {
        b'A'..=b'Z' => Ok(value - b'A'),
        b'a'..=b'z' => Ok(value - b'a' + 26),
        b'0'..=b'9' => Ok(value - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        b'=' => Ok(64),
        _ => Err("contains a non-base64 character".to_owned()),
    }
}

pub const PENDING_VERSION: u32 = 3;
pub const STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingState {
    pub version: u32,
    pub changelists: IndexMap<String, PendingChangelist>,
    #[serde(rename = "chunkOwnership", skip_serializing_if = "Option::is_none")]
    pub chunk_ownership: Option<BTreeMap<String, Vec<ChunkAssignment>>>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub ownership: Option<BTreeMap<String, OwnershipCheckpoint>>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub transition: Option<OwnershipTransition>,
}

// TypeScript optional fields distinguish an absent value from an explicit null.
fn deserialize_optional<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

// deserialize_with keeps nullable fields required instead of defaulting missing fields to None.
fn deserialize_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipBaseIdentity {
    #[serde(deserialize_with = "deserialize_nullable")]
    pub commit: Option<String>,
    pub blob: String,
    pub digest: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipClaim {
    pub id: String,
    pub cl: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OwnershipRegion {
    Keep {
        id: String,
        base_start: u64,
        base_lines: u64,
        work_start: u64,
        work_lines: u64,
    },
    Edit {
        id: String,
        base_start: u64,
        base_lines: u64,
        work_start: u64,
        work_lines: u64,
        cl: String,
    },
    Unresolved {
        id: String,
        base_start: u64,
        base_lines: u64,
        work_start: u64,
        work_lines: u64,
        claims: Vec<OwnershipClaim>,
    },
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextOwnershipCheckpoint {
    pub base_identity: OwnershipBaseIdentity,
    pub base: String,
    pub work: String,
    pub regions: Vec<OwnershipRegion>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub archive: Option<String>,
    pub revision: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnresolvedFileCheckpoint {
    #[serde(deserialize_with = "deserialize_nullable")]
    pub base_identity: Option<OwnershipBaseIdentity>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub base: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub work: Option<String>,
    pub claims: Vec<OwnershipClaim>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub archive: Option<String>,
    pub revision: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum OwnershipCheckpoint {
    Text(TextOwnershipCheckpoint),
    UnresolvedFile(UnresolvedFileCheckpoint),
}

impl OwnershipCheckpoint {
    /// Hashes the TypeScript canonical JSON form, excluding `revision`.
    ///
    /// # Errors
    /// Returns an error if the checkpoint cannot be serialized.
    pub fn digest(&self) -> Result<String, serde_json::Error> {
        let mut data = serde_json::to_value(self)?;
        if let Value::Object(ref mut fields) = data {
            fields.remove("revision");
        }
        Ok(sha256_hex(canonical_json(&data).as_bytes()))
    }
}

/// Frames use image-pool digests in `base` and `work`. Their revision covers decoded images.
pub type TransitionCheckpoint = OwnershipCheckpoint;

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipTransition {
    pub version: u32,
    pub operation_id: String,
    pub command: String,
    pub args: Vec<String>,
    pub source_pending: String,
    pub staged_pending: String,
    pub head: OwnershipTransitionHead,
    pub refs: Vec<OwnershipTransitionRef>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub operation: Option<OwnershipTransitionOperation>,
    pub files: Vec<OwnershipTransitionFile>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipTransitionHead {
    #[serde(deserialize_with = "deserialize_nullable")]
    pub sha: Option<String>,
    #[serde(rename = "ref", deserialize_with = "deserialize_nullable")]
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnershipRefKind {
    Ref,
    DetachedHead,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipTransitionRef {
    pub kind: OwnershipRefKind,
    pub name: String,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub before: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipTransitionOperation {
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub after_changelists: Option<BTreeMap<String, OwnershipChangelistMetadata>>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipChangelistMetadata {
    pub description: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub blocks: Option<Vec<OwnershipTransitionBlock>>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnershipBlockOperation {
    Submit,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipTransitionBlock {
    pub op: OwnershipBlockOperation,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipTransitionFile {
    pub path: String,
    pub depot_path: String,
    pub images: BTreeMap<String, String>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub before_checkpoint: Option<TransitionCheckpoint>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub after_checkpoint: Option<TransitionCheckpoint>,
    pub before_owners: Vec<String>,
    pub after_owners: Vec<String>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub work_before: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub after_file: Option<OwnershipTransitionOpenedFile>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub index: Option<OwnershipIndexDelta>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub write: Option<OwnershipTransitionWrite>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipTransitionOpenedFile {
    pub workspace_path: String,
    pub depot_path: String,
    pub action: OwnershipFileAction,
    #[serde(rename = "type")]
    pub file_type: String,
    pub have_rev: String,
    pub opened_at: String,
    #[serde(
        default,
        deserialize_with = "deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub auto: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnershipFileAction {
    Edit,
    Add,
    Delete,
    Branch,
    Integrate,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipIndexEntry {
    pub mode: String,
    pub oid: String,
    pub stage: u8,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipIndexDelta {
    pub before: Vec<OwnershipIndexEntry>,
    pub after: Vec<OwnershipIndexEntry>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipTransitionWrite {
    #[serde(deserialize_with = "deserialize_nullable")]
    pub before: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingChangelist {
    pub description: String,
    pub files: Vec<OpenedFile>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<PendingChangelistBlock>>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct OpenedFile {
    #[serde(rename = "workspacePath")]
    pub workspace_path: String,
    #[serde(rename = "depotPath")]
    pub depot_path: String,
    pub action: String,
    #[serde(rename = "type")]
    pub file_type: String,
    #[serde(rename = "haveRev")]
    pub have_rev: String,
    #[serde(rename = "openedAt")]
    pub opened_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    #[serde(rename = "movedFrom", default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<String>,
}

impl OpenedFile {
    pub fn head_workspace_path(&self) -> &str {
        self.moved_from.as_deref().unwrap_or(&self.workspace_path)
    }
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingChangelistBlock {
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChunkAssignment {
    #[serde(rename = "headStart")]
    pub head_start: u64,
    #[serde(rename = "headLines")]
    pub head_lines: u64,
    pub cl: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sig: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkspaceState {
    pub version: u32,
    #[serde(rename = "lastKnownHEAD")]
    pub last_known_head: Option<String>,
    #[serde(rename = "lastReconcileAt")]
    pub last_reconcile_at: Option<String>,
    #[serde(rename = "staleCheckout", skip_serializing_if = "Option::is_none")]
    pub stale_checkout: Option<StaleCheckout>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct StaleCheckout {
    pub from: String,
    pub to: String,
}

#[derive(Debug)]
pub enum SidecarError {
    Read {
        path: PathBuf,
        source: io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    InvalidOwnership {
        path: PathBuf,
        detail: String,
    },
    Write {
        path: PathBuf,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    Rename {
        path: PathBuf,
        temp_path: PathBuf,
        source: io::Error,
    },
    UnsupportedVersion {
        path: PathBuf,
        expected: u32,
        found: u32,
    },
}

impl fmt::Display for SidecarError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read sidecar {}: {source}",
                    path.display()
                )
            }
            Self::Parse { path, source } => {
                write!(
                    formatter,
                    "could not parse sidecar {}: {source}",
                    path.display()
                )
            }
            Self::InvalidOwnership { path, detail } => {
                write!(
                    formatter,
                    "invalid ownership state at {}: {detail}",
                    path.display()
                )
            }
            Self::Write { path, source } => {
                write!(
                    formatter,
                    "could not write sidecar {}: {source}",
                    path.display()
                )
            }
            Self::Rename {
                path,
                temp_path,
                source,
            } => write!(
                formatter,
                "could not replace sidecar {} with {}: {source}",
                path.display(),
                temp_path.display()
            ),
            Self::UnsupportedVersion {
                path,
                expected,
                found,
            } => {
                if *found < *expected {
                    write!(
                        formatter,
                        "unsupported sidecar version at {}: expected {expected}, found {found}; run `sd doctor fix` to migrate",
                        path.display()
                    )
                } else {
                    write!(
                        formatter,
                        "unsupported sidecar version at {}: expected {expected}, found {found}",
                        path.display()
                    )
                }
            }
        }
    }
}

impl std::error::Error for SidecarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::InvalidOwnership { .. } => None,
            Self::Write { source, .. } => Some(source.as_ref()),
            Self::Rename { source, .. } => Some(source),
            Self::UnsupportedVersion { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LenientRead<T> {
    pub value: T,
    pub existed: bool,
    pub warning: Option<String>,
}

fn read_state_text(path: &Path) -> io::Result<String> {
    let _sample = crate::perf::sample("state:read");
    fs::read_to_string(path)
}

pub fn read_json_strict<T: DeserializeOwned>(
    path: &Path,
    fallback: T,
) -> Result<(T, bool), SidecarError> {
    let text = match read_state_text(path) {
        Ok(text) => text,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Ok((fallback, false));
        }

        Err(source) => {
            return Err(SidecarError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };

    serde_json::from_str(&text)
        .map(|value| (value, true))
        .map_err(|source| SidecarError::Parse {
            path: path.to_path_buf(),
            source,
        })
}

pub fn parse_json_value<T: DeserializeOwned>(
    path: &Path,
    value: &serde_json::Value,
) -> Result<T, SidecarError> {
    serde_json::from_value(value.clone()).map_err(|source| SidecarError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

pub fn read_json_lenient<T: DeserializeOwned>(path: &Path, fallback: T) -> LenientRead<T> {
    let text = match read_state_text(path) {
        Ok(text) => text,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return LenientRead {
                value: fallback,
                existed: false,
                warning: None,
            };
        }
        Err(source) => {
            return LenientRead {
                value: fallback,
                existed: true,
                warning: Some(format!(
                    "could not read sidecar {}: {source}",
                    path.display()
                )),
            };
        }
    };

    match serde_json::from_str(&text) {
        Ok(value) => LenientRead {
            value,
            existed: true,
            warning: None,
        },
        Err(source) => LenientRead {
            value: fallback,
            existed: true,
            warning: Some(format!(
                "could not parse sidecar {}: {source}",
                path.display()
            )),
        },
    }
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), SidecarError> {
    let mut contents = serde_json::to_vec_pretty(value).map_err(|source| SidecarError::Write {
        path: path.to_path_buf(),
        source: Box::new(source),
    })?;
    contents.push(b'\n');
    write_bytes_atomic(path, &contents)
}

pub fn write_bytes_atomic(path: &Path, contents: &[u8]) -> Result<(), SidecarError> {
    let _sample = crate::perf::sample("state:write");
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|source| SidecarError::Write {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
    }

    let mut temp_path = next_temp_path(path);
    let mut file = loop {
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
        {
            Ok(file) => break file,
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
                temp_path = next_temp_path(path);
            }
            Err(source) => {
                return Err(SidecarError::Write {
                    path: path.to_path_buf(),
                    source: Box::new(source),
                });
            }
        }
    };

    if let Err(source) = file.write_all(contents).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(SidecarError::Write {
            path: path.to_path_buf(),
            source: Box::new(source),
        });
    }
    drop(file);

    if let Err(source) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(SidecarError::Rename {
            path: path.to_path_buf(),
            temp_path,
            source,
        });
    }

    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()),
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(values) => {
            let mut entries = values.iter().collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            format!(
                "{{{}}}",
                entries
                    .iter()
                    .map(|(key, value)| format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_else(|_| "null".to_owned()),
                        canonical_json(value)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_oid(value: &str) -> bool {
    valid_hex(value, 40) || valid_hex(value, 64)
}

fn ownership_require(valid: bool, message: &str) -> Result<(), String> {
    valid.then_some(()).ok_or_else(|| message.to_owned())
}

fn valid_artifact_path(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && !value.contains('\0')
        && !value.starts_with(['/', '\\'])
        && !(value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && value.as_bytes().get(1) == Some(&b':'))
        && !value.split(['/', '\\']).any(|part| part == "..")
}

fn decode_ownership_image(image: &str) -> Result<Vec<u8>, String> {
    let bytes = decode_base64(image)?;
    ownership_require(encode_base64(&bytes) == image, "non-canonical base64 image")?;
    Ok(bytes)
}

fn validate_claims(claims: &[OwnershipClaim]) -> Result<(), String> {
    ownership_require(!claims.is_empty(), "claims must not be empty")?;
    let mut identities = BTreeSet::new();
    for claim in claims {
        ownership_require(
            !claim.id.is_empty() && !claim.cl.is_empty(),
            "claim id and cl must not be empty",
        )?;
        ownership_require(identities.insert(&claim.id), "duplicate claim identity")?;
    }
    Ok(())
}

fn validate_checkpoint_contents(checkpoint: &OwnershipCheckpoint) -> Result<(), String> {
    let (identity, base, work, archive, revision) = match checkpoint {
        OwnershipCheckpoint::Text(checkpoint) => (
            Some(&checkpoint.base_identity),
            Some(checkpoint.base.as_str()),
            Some(checkpoint.work.as_str()),
            &checkpoint.archive,
            &checkpoint.revision,
        ),
        OwnershipCheckpoint::UnresolvedFile(checkpoint) => {
            validate_claims(&checkpoint.claims)?;
            (
                checkpoint.base_identity.as_ref(),
                checkpoint.base.as_deref(),
                checkpoint.work.as_deref(),
                &checkpoint.archive,
                &checkpoint.revision,
            )
        }
    };
    ownership_require(valid_hex(revision, 64), "checkpoint revision is invalid")?;
    ownership_require(
        checkpoint.digest().map_err(|error| error.to_string())? == *revision,
        "checkpoint revision does not match its contents",
    )?;
    if let Some(archive) = archive {
        ownership_require(
            valid_artifact_path(archive),
            "archive must be inside the workspace",
        )?;
    }
    let base = base.map(decode_ownership_image).transpose()?;
    let work = work.map(decode_ownership_image).transpose()?;
    if let Some(identity) = identity {
        ownership_require(
            identity.commit.as_deref().is_none_or(valid_oid) && valid_oid(&identity.blob),
            "base identity commit or blob is invalid",
        )?;
        ownership_require(
            valid_hex(&identity.digest, 64)
                && base
                    .as_ref()
                    .is_some_and(|bytes| sha256_hex(bytes) == identity.digest),
            "checkout-form base digest does not match its image",
        )?;
    }
    let OwnershipCheckpoint::Text(checkpoint) = checkpoint else {
        return Ok(());
    };
    let base_lines = base
        .as_deref()
        .unwrap_or_default()
        .split_inclusive(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    let work_lines = work
        .as_deref()
        .unwrap_or_default()
        .split_inclusive(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    let mut identities = BTreeSet::new();
    let (mut base_end, mut work_end) = (0_u64, 0_u64);
    for region in &checkpoint.regions {
        let (id, base_start, base_count, work_start, work_count) = match region {
            OwnershipRegion::Keep {
                id,
                base_start,
                base_lines,
                work_start,
                work_lines,
            } => (id, *base_start, *base_lines, *work_start, *work_lines),
            OwnershipRegion::Edit {
                id,
                base_start,
                base_lines,
                work_start,
                work_lines,
                cl,
            } => {
                ownership_require(!cl.is_empty(), "edit owner must not be empty")?;
                (id, *base_start, *base_lines, *work_start, *work_lines)
            }
            OwnershipRegion::Unresolved {
                id,
                base_start,
                base_lines,
                work_start,
                work_lines,
                claims,
            } => {
                validate_claims(claims)?;
                (id, *base_start, *base_lines, *work_start, *work_lines)
            }
        };
        ownership_require(!id.is_empty(), "region id must not be empty")?;
        ownership_require(identities.insert(id), "duplicate region identity")?;
        // The wire contract uses JavaScript's Number.MAX_SAFE_INTEGER for offsets.
        ownership_require(
            [base_start, base_count, work_start, work_count]
                .iter()
                .all(|offset| *offset <= 9_007_199_254_740_991),
            "region offset is not a safe integer",
        )?;
        ownership_require(
            base_start == base_end && work_start == work_end,
            "region does not continue the ordered partition",
        )?;
        ownership_require(base_count != 0 || work_count != 0, "region has no extent")?;
        base_end += base_count;
        work_end += work_count;
        let base_range = usize::try_from(base_start)
            .ok()
            .zip(usize::try_from(base_end).ok())
            .and_then(|(start, end)| base_lines.get(start..end));
        let work_range = usize::try_from(work_start)
            .ok()
            .zip(usize::try_from(work_end).ok())
            .and_then(|(start, end)| work_lines.get(start..end));
        let (Some(base_range), Some(work_range)) = (base_range, work_range) else {
            return Err("region exceeds its image".to_owned());
        };
        if matches!(region, OwnershipRegion::Keep { .. }) {
            ownership_require(base_range == work_range, "keep region changes bytes")?;
        }
    }
    ownership_require(
        usize::try_from(base_end).ok() == Some(base_lines.len())
            && usize::try_from(work_end).ok() == Some(work_lines.len()),
        "region tape does not reconstruct the complete images",
    )
}

fn validate_checkpoint(
    path: &Path,
    depot_path: &str,
    checkpoint: &OwnershipCheckpoint,
) -> Result<(), SidecarError> {
    validate_checkpoint_contents(checkpoint).map_err(|detail| SidecarError::InvalidOwnership {
        path: path.to_path_buf(),
        detail: format!("{depot_path}: {detail}"),
    })
}

fn validate_transition(path: &Path, transition: &OwnershipTransition) -> Result<(), SidecarError> {
    validate_transition_contents(transition).map_err(|detail| SidecarError::InvalidOwnership {
        path: path.to_path_buf(),
        detail: format!("ownership transition: {detail}"),
    })
}

fn validate_owners(owners: &[String]) -> Result<(), String> {
    let mut identities = BTreeSet::new();
    for owner in owners {
        ownership_require(!owner.is_empty(), "owner must not be empty")?;
        ownership_require(identities.insert(owner), "duplicate owner")?;
    }
    Ok(())
}

fn validate_index_entries(entries: &[OwnershipIndexEntry]) -> Result<(), String> {
    let mut stages = BTreeSet::new();
    for entry in entries {
        ownership_require(
            matches!(
                entry.mode.as_str(),
                "100644" | "100755" | "120000" | "160000"
            ) && valid_oid(&entry.oid)
                && entry.stage <= 3,
            "invalid index entry",
        )?;
        ownership_require(stages.insert(entry.stage), "duplicate index stage")?;
    }
    Ok(())
}

fn transition_image(
    images: &BTreeMap<String, String>,
    digest: &Option<String>,
) -> Result<Option<String>, String> {
    digest
        .as_ref()
        .map(|digest| {
            ownership_require(valid_hex(digest, 64), "invalid image reference")?;
            images
                .get(digest)
                .cloned()
                .ok_or_else(|| format!("missing image {digest}"))
        })
        .transpose()
}

fn validate_transition_frame(
    images: &BTreeMap<String, String>,
    frame: &TransitionCheckpoint,
) -> Result<(), String> {
    let mut checkpoint = frame.clone();
    match &mut checkpoint {
        OwnershipCheckpoint::Text(checkpoint) => {
            checkpoint.base = transition_image(images, &Some(checkpoint.base.clone()))?
                .ok_or_else(|| "text frame has no base image".to_owned())?;
            checkpoint.work = transition_image(images, &Some(checkpoint.work.clone()))?
                .ok_or_else(|| "text frame has no work image".to_owned())?;
        }
        OwnershipCheckpoint::UnresolvedFile(checkpoint) => {
            checkpoint.base = transition_image(images, &checkpoint.base)?;
            checkpoint.work = transition_image(images, &checkpoint.work)?;
        }
    }
    validate_checkpoint_contents(&checkpoint)
}

fn transition_path_key(path: &str) -> String {
    let path = if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    };
    let separator = std::path::MAIN_SEPARATOR;
    let mut normalized = path
        .split(separator)
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join(std::path::MAIN_SEPARATOR_STR);
    if normalized.is_empty() {
        normalized.push('.');
    }
    if path.ends_with(separator) {
        normalized.push(separator);
    }
    if cfg!(windows) {
        normalized = normalized.to_lowercase();
    }
    normalized
}

fn validate_transition_contents(transition: &OwnershipTransition) -> Result<(), String> {
    ownership_require(transition.version == 1, "unsupported transition version")?;
    ownership_require(
        !transition.operation_id.is_empty() && !transition.command.is_empty(),
        "operationId and command must not be empty",
    )?;
    ownership_require(
        valid_hex(&transition.source_pending, 64) && valid_hex(&transition.staged_pending, 64),
        "invalid pending-state digest",
    )?;
    ownership_require(
        transition.head.sha.as_deref().is_none_or(valid_oid)
            && transition
                .head
                .reference
                .as_ref()
                .is_none_or(|reference| !reference.is_empty()),
        "invalid transition head",
    )?;
    let mut refs = BTreeSet::new();
    for reference in &transition.refs {
        let valid_target = match reference.kind {
            OwnershipRefKind::Ref => reference.name.starts_with("refs/"),
            OwnershipRefKind::DetachedHead => reference.name == "HEAD",
        };
        ownership_require(
            valid_target && refs.insert(&reference.name),
            "invalid or repeated ref target",
        )?;
        ownership_require(
            reference.before.as_deref().is_none_or(valid_oid)
                && reference.after.as_deref().is_none_or(valid_oid),
            "invalid ref object id",
        )?;
    }
    let mut paths = BTreeSet::new();
    let mut depots = BTreeSet::new();
    for file in &transition.files {
        ownership_require(
            valid_artifact_path(&file.path) && !file.depot_path.is_empty(),
            "target must be inside the worktree and have a depot path",
        )?;
        ownership_require(
            paths.insert(transition_path_key(&file.path)) && depots.insert(&file.depot_path),
            "repeated transition target",
        )?;
        for (digest, image) in &file.images {
            ownership_require(
                valid_hex(digest, 64) && sha256_hex(&decode_ownership_image(image)?) == *digest,
                "image digest mismatch",
            )?;
        }
        for frame in [&file.before_checkpoint, &file.after_checkpoint]
            .into_iter()
            .flatten()
        {
            validate_transition_frame(&file.images, frame)?;
        }
        validate_owners(&file.before_owners)?;
        validate_owners(&file.after_owners)?;
        if let Some(digest) = &file.work_before {
            ownership_require(valid_hex(digest, 64), "invalid observed work digest")?;
        }
        if let Some(index) = &file.index {
            validate_index_entries(&index.before)?;
            validate_index_entries(&index.after)?;
        }
        if let Some(write) = &file.write {
            transition_image(&file.images, &write.before)?;
            transition_image(&file.images, &write.after)?;
            ownership_require(
                write.before == file.work_before,
                "write pre-image does not match the observed work digest",
            )?;
        }
    }
    Ok(())
}

fn validate_typescript_ownership(path: &Path, pending: &PendingState) -> Result<(), SidecarError> {
    if pending.chunk_ownership.is_some()
        && (pending.ownership.is_some() || pending.transition.is_some())
    {
        return Err(SidecarError::InvalidOwnership {
            path: path.to_path_buf(),
            detail: "mixed chunkOwnership and TypeScript ownership state is unsupported".to_owned(),
        });
    }
    if let Some(ownership) = &pending.ownership {
        for (depot_path, checkpoint) in ownership {
            validate_checkpoint(path, depot_path, checkpoint)?;
        }
    }
    if let Some(transition) = &pending.transition {
        validate_transition(path, transition)?;
    }
    Ok(())
}

pub fn read_pending(
    path: &Path,
    fallback: PendingState,
) -> Result<(PendingState, bool), SidecarError> {
    let (value, existed) = read_json_strict(path, fallback)?;
    Ok((validated_pending(path, value)?, existed))
}

/// Parses saved pending state. `path` names the source in errors.
pub(crate) fn parse_pending(path: &Path, bytes: &[u8]) -> Result<PendingState, SidecarError> {
    let value = serde_json::from_slice(bytes).map_err(|source| SidecarError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    validated_pending(path, value)
}

fn validated_pending(path: &Path, mut value: PendingState) -> Result<PendingState, SidecarError> {
    validate_version(path, value.version, PENDING_VERSION)?;
    validate_typescript_ownership(path, &value)?;
    if let Some(repo_root) = pending_repo_root(path) {
        for changelist in value.changelists.values_mut() {
            for file in &mut changelist.files {
                file.workspace_path =
                    normalize_pending_workspace_path(&repo_root, &file.workspace_path);
            }
        }
    }
    Ok(value)
}

pub(crate) fn inspect_legacy_pending_version(path: &Path) -> Result<Option<u32>, SidecarError> {
    let text = match read_state_text(path) {
        Ok(text) => text,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(SidecarError::Read {
                path: path.to_path_buf(),
                source,
            })
        }
    };
    let mut value: PendingState =
        serde_json::from_str(&text).map_err(|source| SidecarError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    match value.version {
        PENDING_VERSION => {
            validate_typescript_ownership(path, &value)?;
            Ok(None)
        }
        1 => {
            migrate_pending_legacy(&mut value);
            validate_typescript_ownership(path, &value)?;
            Ok(Some(1))
        }
        2 => {
            value.version = PENDING_VERSION;
            validate_typescript_ownership(path, &value)?;
            Ok(Some(2))
        }
        found => Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected: PENDING_VERSION,
            found,
        }),
    }
}

pub(crate) fn migrate_legacy_pending_for_doctor(path: &Path) -> Result<bool, SidecarError> {
    let text = match read_state_text(path) {
        Ok(text) => text,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(SidecarError::Read {
                path: path.to_path_buf(),
                source,
            })
        }
    };
    let mut value: PendingState =
        serde_json::from_str(&text).map_err(|source| SidecarError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    match value.version {
        PENDING_VERSION => {
            validate_typescript_ownership(path, &value)?;
            return Ok(false);
        }
        1 => migrate_pending_legacy(&mut value),
        2 => value.version = PENDING_VERSION,
        found => {
            return Err(SidecarError::UnsupportedVersion {
                path: path.to_path_buf(),
                expected: PENDING_VERSION,
                found,
            });
        }
    }
    write_pending(path, &value)?;
    Ok(true)
}

fn pending_repo_root(path: &Path) -> Option<PathBuf> {
    let worktree_dir = path.parent()?;
    let worktrees_dir = worktree_dir.parent()?;
    let sd_dir = worktrees_dir.parent()?;
    let repo_root = sd_dir.parent()?;
    if worktrees_dir
        .file_name()
        .is_some_and(|name| name == "worktrees")
        && sd_dir.file_name().is_some_and(|name| name == ".sd")
    {
        Some(repo_root.to_path_buf())
    } else {
        None
    }
}

fn normalize_pending_workspace_path(repo_root: &Path, workspace_path: &str) -> String {
    let declared = PathBuf::from(workspace_path);
    if declared.is_absolute() {
        if let Ok(relative) = declared.strip_prefix(repo_root) {
            return relative.to_string_lossy().replace('\\', "/");
        }
        if let (Ok(canonical_root), Ok(canonical_declared)) =
            (fs::canonicalize(repo_root), fs::canonicalize(&declared))
        {
            if let Ok(relative) = canonical_declared.strip_prefix(canonical_root) {
                return relative.to_string_lossy().replace('\\', "/");
            }
        }
    }
    workspace_path.replace('\\', "/")
}

fn migrate_pending_legacy(value: &mut PendingState) {
    let mut files = BTreeMap::<String, OpenedFile>::new();
    let mut blocks = Vec::<PendingChangelistBlock>::new();

    if let Some(default) = value.changelists.get("default") {
        if let Some(default_blocks) = &default.blocks {
            blocks.extend(default_blocks.iter().cloned());
        }
    }

    for changelist in value.changelists.values() {
        if !changelist.files.is_empty() {
            if let Some(changelist_blocks) = &changelist.blocks {
                for block in changelist_blocks {
                    if !blocks
                        .iter()
                        .any(|existing| existing.op == block.op && existing.reason == block.reason)
                    {
                        blocks.push(block.clone());
                    }
                }
            }
        }

        for opened in &changelist.files {
            match files.get_mut(&opened.depot_path) {
                Some(previous) if previous.auto == Some(true) && opened.auto != Some(true) => {
                    *previous = opened.clone();
                }
                None => {
                    files.insert(opened.depot_path.clone(), opened.clone());
                }
                _ => {}
            }
        }
    }

    for changelist in value.changelists.values_mut() {
        changelist.files.clear();
    }

    if !value.changelists.contains_key("default") {
        value.changelists.insert(
            "default".to_owned(),
            PendingChangelist {
                description: "<created by soda; use 'sd change' to add description>".to_owned(),
                files: Vec::new(),
                created_at: "1970-01-01T00:00:00.000Z".to_owned(),
                updated_at: "1970-01-01T00:00:00.000Z".to_owned(),
                blocks: None,
            },
        );
    }

    if let Some(default) = value.changelists.get_mut("default") {
        default.files = files.into_values().collect();
        default.blocks = (!blocks.is_empty()).then_some(blocks);
    }
    value.version = PENDING_VERSION;
    value.chunk_ownership = None;
}

pub fn read_state(path: &Path, fallback: WorkspaceState) -> LenientRead<WorkspaceState> {
    let fallback_for_version = fallback.clone();
    let mut result = read_json_lenient(path, fallback);
    if result.value.version != STATE_VERSION {
        let found = result.value.version;
        result.value = fallback_for_version;
        let version_warning = if found < STATE_VERSION {
            format!(
                "unsupported sidecar version at {}: expected {STATE_VERSION}, found {found}; run `sd doctor fix` to migrate",
                path.display()
            )
        } else {
            format!(
                "unsupported sidecar version at {}: expected {STATE_VERSION}, found {found}",
                path.display()
            )
        };
        result.warning = Some(match result.warning.take() {
            Some(warning) => format!("{warning}; {version_warning}"),
            None => version_warning,
        });
    }
    result
}

pub fn read_state_strict(
    path: &Path,
    fallback: WorkspaceState,
) -> Result<(WorkspaceState, bool), SidecarError> {
    let (value, existed) = read_json_strict(path, fallback)?;
    validate_version(path, value.version, STATE_VERSION)?;
    Ok((value, existed))
}

pub fn write_pending(path: &Path, value: &PendingState) -> Result<(), SidecarError> {
    let mut normalized = value.clone();
    validate_version(path, normalized.version, PENDING_VERSION)?;
    validate_typescript_ownership(path, &normalized)?;
    if let Some(repo_root) = pending_repo_root(path) {
        for changelist in normalized.changelists.values_mut() {
            for file in &mut changelist.files {
                file.workspace_path =
                    normalize_pending_workspace_path(&repo_root, &file.workspace_path);
            }
        }
    }
    write_json_atomic(path, &normalized)
}

pub fn write_state(path: &Path, value: &WorkspaceState) -> Result<(), SidecarError> {
    validate_version(path, value.version, STATE_VERSION)?;
    write_json_atomic(path, value)
}

fn validate_version(path: &Path, found: u32, expected: u32) -> Result<(), SidecarError> {
    if found == expected {
        Ok(())
    } else {
        Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected,
            found,
        })
    }
}

pub(crate) fn reject_duplicate_json_keys(text: &str) -> Result<(), String> {
    reject_duplicate_json_keys_slice(text.as_bytes())
}

pub(crate) fn reject_duplicate_json_keys_slice(bytes: &[u8]) -> Result<(), String> {
    struct UniqueJson;

    impl<'de> serde::de::DeserializeSeed<'de> for UniqueJson {
        type Value = ();

        fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(UniqueJsonVisitor)
        }
    }

    struct UniqueJsonVisitor;

    impl<'de> serde::de::Visitor<'de> for UniqueJsonVisitor {
        type Value = ();

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("any valid JSON value with unique object keys")
        }

        fn visit_bool<E>(self, _value: bool) -> Result<(), E> {
            Ok(())
        }

        fn visit_i64<E>(self, _value: i64) -> Result<(), E> {
            Ok(())
        }

        fn visit_u64<E>(self, _value: u64) -> Result<(), E> {
            Ok(())
        }

        fn visit_f64<E>(self, _value: f64) -> Result<(), E> {
            Ok(())
        }

        fn visit_str<E>(self, _value: &str) -> Result<(), E> {
            Ok(())
        }

        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_none<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            while seq.next_element_seed(UniqueJson)?.is_some() {}
            Ok(())
        }

        fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut seen = BTreeSet::new();
            while let Some(key) = map.next_key::<String>()? {
                if !seen.insert(key.clone()) {
                    return Err(serde::de::Error::custom(format!(
                        "duplicate JSON key `{key}`"
                    )));
                }
                map.next_value_seed(UniqueJson)?;
            }
            Ok(())
        }
    }

    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    serde::de::DeserializeSeed::deserialize(UniqueJson, &mut deserializer)
        .map_err(|error| error.to_string())?;
    deserializer.end().map_err(|error| error.to_string())
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn next_temp_path(path: &Path) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut candidate = path.as_os_str().to_os_string();
    candidate.push(format!(".tmp.{timestamp}.{counter}"));
    PathBuf::from(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn sample_pending() -> PendingState {
        let mut changelists = IndexMap::new();
        changelists.insert(
            "default".to_owned(),
            PendingChangelist {
                description: "work".to_owned(),
                files: vec![OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "17".to_owned(),
                    opened_at: "2026-01-02T03:04:05.000Z".to_owned(),
                    auto: Some(true),
                    moved_from: None,
                }],
                created_at: "2026-01-02T03:04:05.000Z".to_owned(),
                updated_at: "2026-01-02T03:05:05.000Z".to_owned(),
                blocks: Some(vec![PendingChangelistBlock {
                    op: "submit".to_owned(),
                    reason: Some("review".to_owned()),
                }]),
            },
        );
        let mut chunk_ownership = BTreeMap::new();
        chunk_ownership.insert(
            "//depot/src/main.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 4,
                head_lines: 3,
                cl: "default".to_owned(),
                sig: Some("signature".to_owned()),
            }],
        );
        PendingState {
            version: PENDING_VERSION,
            changelists,
            chunk_ownership: Some(chunk_ownership),
            ownership: None,
            transition: None,
        }
    }

    fn sample_state() -> WorkspaceState {
        WorkspaceState {
            version: STATE_VERSION,
            last_known_head: Some("0123456789abcdef".to_owned()),
            last_reconcile_at: Some("2026-01-02T03:04:05.000Z".to_owned()),
            stale_checkout: Some(StaleCheckout {
                from: "old".to_owned(),
                to: "new".to_owned(),
            }),
        }
    }

    fn test_path(name: &str) -> PathBuf {
        static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
        let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        PathBuf::from("target")
            .join("sidecar-tests")
            .join(format!("{name}-{counter}"))
    }

    fn remove_test_path(path: &Path) {
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn pending_and_state_round_trip_with_camel_case_names() {
        let pending = sample_pending();
        let pending_json = serde_json::to_string(&pending).required("serialize pending");
        assert!(pending_json.contains("\"createdAt\""));
        assert!(pending_json.contains("\"workspacePath\""));
        assert!(pending_json.contains("\"haveRev\""));
        assert!(pending_json.contains("\"chunkOwnership\""));
        assert_eq!(
            serde_json::from_str::<PendingState>(&pending_json).required("parse pending"),
            pending
        );

        let state = sample_state();
        let state_json = serde_json::to_string(&state).required("serialize state");
        assert!(state_json.contains("\"lastKnownHEAD\""));
        assert!(state_json.contains("\"lastReconcileAt\""));
        assert!(state_json.contains("\"staleCheckout\""));
        assert_eq!(
            serde_json::from_str::<WorkspaceState>(&state_json).required("parse state"),
            state
        );
    }

    #[test]
    fn typescript_pending_ownership_and_transition_survive_native_round_trip() {
        let source = r#"{
  "version": 3,
  "changelists": {
    "default": {
      "description": "<created by soda; use 'sd change' to add description>",
      "files": [],
      "createdAt": "1970-01-01T00:00:00.000Z",
      "updatedAt": "1970-01-01T00:00:00.000Z"
    }
  },
  "ownership": {
    "//depot/src/main.rs": {
      "kind": "text",
      "baseIdentity": {
        "commit": "0123456789abcdef0123456789abcdef01234567",
        "blob": "fedcba9876543210fedcba9876543210fedcba98",
        "digest": "f34848ca92665c342abd5816c9e3eda0e82180671195362bcd0080544a3bc2ac"
      },
      "base": "YmFzZQo=",
      "work": "YmFzZQo=",
      "regions": [
        {
          "id": "region-1",
          "baseStart": 0,
          "baseLines": 1,
          "workStart": 0,
          "workLines": 1,
          "kind": "keep"
        }
      ],
      "revision": "b80cc2c741ef67798a28145145206917110614a4a9fcc2ad1bb73bc4b4688f67"
    }
  },
  "transition": {
    "version": 1,
    "operationId": "operation-1",
    "command": "submit",
    "args": [],
    "sourcePending": "0000000000000000000000000000000000000000000000000000000000000000",
    "stagedPending": "0000000000000000000000000000000000000000000000000000000000000000",
    "head": { "sha": null, "ref": null },
    "files": [],
    "refs": []
  }
}"#;

        let pending: PendingState =
            serde_json::from_str(source).required("parse TypeScript pending oracle");
        let encoded = serde_json::to_string_pretty(&pending).required("serialize pending");

        assert!(encoded.contains("\"ownership\""));
        assert!(encoded.contains("\"transition\""));
        assert!(encoded.contains("\"operationId\": \"operation-1\""));
    }

    #[test]
    fn typescript_pending_rejects_a_mismatched_ownership_revision() {
        let root = test_path("pending-invalid-ownership-revision");
        fs::create_dir_all(&root).required("create test directory");
        let pending_path = root.join("pending.json");
        fs::write(
            &pending_path,
            br#"{
  "version": 3,
  "changelists": {
    "default": {
      "description": "<created by soda; use 'sd change' to add description>",
      "files": [],
      "createdAt": "1970-01-01T00:00:00.000Z",
      "updatedAt": "1970-01-01T00:00:00.000Z"
    }
  },
  "ownership": {
    "//depot/src/main.rs": {
      "kind": "text",
      "baseIdentity": {
        "commit": "0123456789abcdef0123456789abcdef01234567",
        "blob": "fedcba9876543210fedcba9876543210fedcba98",
        "digest": "0000000000000000000000000000000000000000000000000000000000000000"
      },
      "base": "MSNhCg==",
      "work": "QSNhCg==",
      "regions": [
        {
          "id": "region-1",
          "baseStart": 0,
          "baseLines": 1,
          "workStart": 0,
          "workLines": 1,
          "kind": "keep"
        }
      ],
      "revision": "not-the-checkpoint-digest"
    }
  }
}"#,
        )
        .required("write mismatched ownership pending state");

        let result = read_pending(&pending_path, sample_pending());

        assert!(result.is_err());
        remove_test_path(&root);
    }

    #[test]
    fn strict_reads_use_missing_fallback_and_reject_malformed_json() {
        let root = test_path("strict");
        let missing = root.join("missing.json");
        let fallback = sample_pending();
        let (value, existed) =
            read_json_strict(&missing, fallback.clone()).required("missing fallback");
        assert_eq!(value, fallback);
        assert!(!existed);

        fs::create_dir_all(&root).required("create test directory");
        let malformed = root.join("malformed.json");
        fs::write(&malformed, b"{not-json").required("write malformed JSON");
        let error = read_json_strict::<PendingState>(&malformed, sample_pending())
            .required_err("malformed JSON must fail");
        assert!(matches!(error, SidecarError::Parse { path, .. } if path == malformed));
        remove_test_path(&root);
    }

    #[test]
    fn lenient_reads_fallback_with_warnings_for_malformed_and_old_versions() {
        let root = test_path("lenient");
        fs::create_dir_all(&root).required("create test directory");
        let fallback = sample_state();

        let malformed = root.join("malformed.json");
        fs::write(&malformed, b"{not-json").required("write malformed JSON");
        let malformed_result = read_state(&malformed, fallback.clone());
        assert_eq!(malformed_result.value, fallback);
        assert!(malformed_result.existed);
        assert!(malformed_result.warning.is_some());

        let unsupported = root.join("unsupported.json");
        let unsupported_json = r#"{
  "version": 2,
  "lastKnownHEAD": null,
  "lastReconcileAt": null
}"#;
        fs::write(&unsupported, unsupported_json).required("write unsupported JSON");
        let unsupported_result = read_state(&unsupported, fallback.clone());
        assert_eq!(unsupported_result.value, fallback);
        assert!(unsupported_result.existed);
        let warning = unsupported_result.warning.required("version warning");
        assert!(warning.contains("unsupported sidecar version"));
        assert!(warning.contains(&unsupported.display().to_string()));
        remove_test_path(&root);
    }

    #[test]
    fn atomic_write_creates_parents_adds_one_newline_and_replaces_file() {
        let root = test_path("atomic");
        let destination = root.join("nested").join("state.json");
        write_json_atomic(&destination, &sample_state()).required("first atomic write");
        let first = fs::read(&destination).required("read first write");
        assert!(destination.parent().required("parent").is_dir());
        assert!(first.ends_with(b"\n"));
        assert!(!first[..first.len() - 1].ends_with(b"\n"));

        let replacement = WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        };
        write_json_atomic(&destination, &replacement).required("replacement atomic write");
        let second = fs::read_to_string(&destination).required("read replacement");
        assert_eq!(
            serde_json::from_str::<WorkspaceState>(&second).required("parse replacement"),
            replacement
        );
        assert!(second.ends_with('\n'));
        assert!(!second[..second.len() - 1].ends_with('\n'));
        remove_test_path(&root);
    }

    #[test]
    fn write_wrappers_reject_unsupported_versions_before_touching_destination() {
        let root = test_path("version-rejection");
        fs::create_dir_all(&root).required("create test directory");
        let pending_path = root.join("pending.json");
        let state_path = root.join("state.json");
        fs::write(&pending_path, b"pending-original").required("write pending sentinel");
        fs::write(&state_path, b"state-original").required("write state sentinel");

        let mut invalid_pending = sample_pending();
        invalid_pending.version = 1;
        let pending_error = write_pending(&pending_path, &invalid_pending)
            .required_err("legacy pending version must be rejected on write");
        assert!(matches!(
            pending_error,
            SidecarError::UnsupportedVersion { ref path, expected: 3, found: 1 }
                if path == &pending_path
        ));
        assert!(pending_error.to_string().contains("sd doctor fix"));
        assert_eq!(
            fs::read(&pending_path).required("read pending sentinel"),
            b"pending-original"
        );

        let mut invalid_state = sample_state();
        invalid_state.version = 2;
        let state_error =
            write_state(&state_path, &invalid_state).required_err("state version must be rejected");
        assert!(matches!(
            state_error,
            SidecarError::UnsupportedVersion { path, expected: 1, found: 2 }
                if path == state_path
        ));
        assert_eq!(
            fs::read(&state_path).required("read state sentinel"),
            b"state-original"
        );
        remove_test_path(&root);
    }

    #[test]
    fn read_pending_rejects_v1_and_v2_until_doctor_migrates_to_v3() {
        let root = test_path("pending-legacy-migration");
        fs::create_dir_all(&root).required("create test directory");
        let pending_path = root.join("pending.json");
        let mut pending = sample_pending();
        pending.version = 1;
        pending.changelists.insert(
            "second".to_owned(),
            PendingChangelist {
                description: String::new(),
                files: pending.changelists["default"].files.clone(),
                created_at: String::new(),
                updated_at: String::new(),
                blocks: None,
            },
        );
        write_json_atomic(&pending_path, &pending).required("write legacy pending");

        let v1_error = read_pending(&pending_path, sample_pending())
            .required_err("normal read_pending must reject v1");
        assert!(v1_error.to_string().contains("sd doctor fix"));
        assert_eq!(
            inspect_legacy_pending_version(&pending_path).required("inspect v1"),
            Some(1)
        );
        assert!(migrate_legacy_pending_for_doctor(&pending_path).required("doctor migrates v1"));

        let (migrated, existed) =
            read_pending(&pending_path, sample_pending()).required("read migrated v1 pending");
        assert!(existed);
        assert_eq!(migrated.version, PENDING_VERSION);
        assert!(migrated.chunk_ownership.is_none());
        assert_eq!(migrated.changelists["default"].files.len(), 1);
        assert!(migrated.changelists["second"].files.is_empty());

        let mut v2 = sample_pending();
        v2.version = 2;
        v2.changelists.insert(
            "second".to_owned(),
            PendingChangelist {
                description: String::new(),
                files: v2.changelists["default"].files.clone(),
                created_at: String::new(),
                updated_at: String::new(),
                blocks: None,
            },
        );
        write_json_atomic(&pending_path, &v2).required("write named v2 pending");
        let v2_error = read_pending(&pending_path, sample_pending())
            .required_err("normal read_pending must reject v2");
        assert!(v2_error.to_string().contains("sd doctor fix"));
        assert_eq!(
            inspect_legacy_pending_version(&pending_path).required("inspect v2"),
            Some(2)
        );
        assert!(migrate_legacy_pending_for_doctor(&pending_path).required("doctor migrates v2"));

        let (upgraded, existed) =
            read_pending(&pending_path, sample_pending()).required("read migrated v2 pending");
        assert!(existed);
        assert_eq!(upgraded.version, PENDING_VERSION);
        assert_eq!(upgraded.changelists["default"].files.len(), 1);
        assert_eq!(upgraded.changelists["second"].files.len(), 1);

        remove_test_path(&root);
    }

    #[test]
    fn optional_fields_are_omitted_when_absent() {
        let mut changelists = IndexMap::new();
        changelists.insert(
            "default".to_owned(),
            PendingChangelist {
                description: "empty".to_owned(),
                files: vec![OpenedFile {
                    workspace_path: "a".to_owned(),
                    depot_path: "//depot/a".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "now".to_owned(),
                    auto: None,
                    moved_from: None,
                }],
                created_at: "now".to_owned(),
                updated_at: "now".to_owned(),
                blocks: None,
            },
        );
        let pending_json = serde_json::to_string(&PendingState {
            version: PENDING_VERSION,
            changelists,
            chunk_ownership: None,
            ownership: None,
            transition: None,
        })
        .required("serialize optional pending fields");
        assert!(!pending_json.contains("chunkOwnership"));
        assert!(!pending_json.contains("\"blocks\""));
        assert!(!pending_json.contains("\"auto\""));

        let assignment_json = serde_json::to_string(&ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: "default".to_owned(),
            sig: None,
        })
        .required("serialize optional assignment");
        assert!(!assignment_json.contains("\"sig\""));

        let block_json = serde_json::to_string(&PendingChangelistBlock {
            op: "submit".to_owned(),
            reason: None,
        })
        .required("serialize optional block");
        assert!(!block_json.contains("\"reason\""));

        let state_json = serde_json::to_string(&WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        })
        .required("serialize optional state fields");
        assert!(!state_json.contains("\"staleCheckout\""));
    }
}
