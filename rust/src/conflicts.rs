use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::sidecar::{self, SidecarError};
use crate::workspace_init::cli_workspace;
use crate::workspace_paths::WorkspacePaths;

pub const CARRIED_CONFLICTS_VERSION: u32 = 3;
pub const CARRY_JOURNAL_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CarriedConflictStore {
    pub version: u32,
    pub conflicts: Vec<CarriedConflict>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CarriedConflict {
    pub path: String,
    #[serde(rename = "currentRef", skip_serializing_if = "Option::is_none")]
    pub current_ref: Option<String>,
    #[serde(rename = "otherRef", skip_serializing_if = "Option::is_none")]
    pub other_ref: Option<String>,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    #[serde(rename = "baseMode", skip_serializing_if = "Option::is_none")]
    pub base_mode: Option<i32>,
    #[serde(rename = "oursMode", skip_serializing_if = "Option::is_none")]
    pub ours_mode: Option<i32>,
    #[serde(rename = "theirsMode", skip_serializing_if = "Option::is_none")]
    pub theirs_mode: Option<i32>,
    #[serde(rename = "markerBytes", skip_serializing_if = "Option::is_none")]
    pub marker_bytes: Option<String>,
    #[serde(
        rename = "tripleHash",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub triple_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<BTreeMap<String, ChunkDecision>>,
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
    let fallback = CarriedConflictStore {
        version: CONFLICTS_VERSION,
        conflicts: Vec::new(),
    };
    let (store, _) = sidecar::read_json_strict(path, fallback)?;
    if store.version != CONFLICTS_VERSION {
        return Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected: CONFLICTS_VERSION,
            found: store.version,
        });
    }
    Ok(store.conflicts)
}

pub fn read_conflict_store(path: &Path) -> Result<(CarriedConflictStore, bool), SidecarError> {
    let fallback = CarriedConflictStore {
        version: CONFLICTS_VERSION,
        conflicts: Vec::new(),
    };
    let (store, existed) = sidecar::read_json_strict(path, fallback)?;
    if store.version != CONFLICTS_VERSION {
        return Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected: CONFLICTS_VERSION,
            found: store.version,
        });
    }
    Ok((store, existed))
}

pub fn write_conflict_store(
    path: &Path,
    conflicts: Vec<CarriedConflict>,
) -> Result<(), SidecarError> {
    sidecar::write_json_atomic(
        path,
        &CarriedConflictStore {
            version: CONFLICTS_VERSION,
            conflicts,
        },
    )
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
    if !args.is_empty() {
        return Err(ConflictsError::Invalid("usage: conflicts".to_owned()));
    }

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
        let context = cli_workspace(requested_root, timestamp)
            .map_err(|error| ConflictsError::Failed(error.to_string()))?;
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let conflict_path = paths.conflicts_path(&context.worktree);
        let (store, existed) = read_conflict_store(&conflict_path)
            .map_err(|error| ConflictsError::Failed(error.to_string()))?;
        if existed {
            return store
                .conflicts
                .into_iter()
                .map(|conflict| {
                    Ok(json!({
                        "path": conflict.path,
                        "cls": [],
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
        read_carried_conflicts, read_carry_journal, CARRIED_CONFLICTS_VERSION,
        CARRY_JOURNAL_VERSION,
    };
    use crate::sidecar::SidecarError;
    use crate::test_support::Required;
    use serde_json::json;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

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
}
