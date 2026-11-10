use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const PENDING_VERSION: u32 = 3;
pub const STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingState {
    pub version: u32,
    pub changelists: IndexMap<String, PendingChangelist>,
    #[serde(rename = "chunkOwnership", skip_serializing_if = "Option::is_none")]
    pub chunk_ownership: Option<BTreeMap<String, Vec<ChunkAssignment>>>,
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
            } => write!(
                formatter,
                "unsupported sidecar version at {}: expected {expected}, found {found}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for SidecarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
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

pub fn read_json_strict<T: DeserializeOwned>(
    path: &Path,
    fallback: T,
) -> Result<(T, bool), SidecarError> {
    let text = match fs::read_to_string(path) {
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
    let text = match fs::read_to_string(path) {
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

    if let Err(source) = file.write_all(&contents).and_then(|_| file.sync_all()) {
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

pub fn read_pending(
    path: &Path,
    fallback: PendingState,
) -> Result<(PendingState, bool), SidecarError> {
    let (mut value, existed) = read_json_strict(path, fallback)?;
    if value.version == 1 {
        migrate_pending_legacy(&mut value);
    } else if value.version == 2 {
        value.version = PENDING_VERSION;
    } else {
        validate_version(path, value.version, PENDING_VERSION)?;
    }
    if let Some(repo_root) = pending_repo_root(path) {
        for changelist in value.changelists.values_mut() {
            for file in &mut changelist.files {
                file.workspace_path =
                    normalize_pending_workspace_path(&repo_root, &file.workspace_path);
            }
        }
    }
    Ok((value, existed))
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
        let version_warning = format!(
            "unsupported sidecar version at {}: expected {STATE_VERSION}, found {found}",
            path.display()
        );
        result.warning = Some(match result.warning.take() {
            Some(warning) => format!("{warning}; {version_warning}"),
            None => version_warning,
        });
    }
    result
}

pub fn write_pending(path: &Path, value: &PendingState) -> Result<(), SidecarError> {
    let mut normalized = value.clone();
    if normalized.version == 1 {
        migrate_pending_legacy(&mut normalized);
    } else if normalized.version == 2 {
        normalized.version = PENDING_VERSION;
    } else {
        validate_version(path, normalized.version, PENDING_VERSION)?;
    }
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
        write_pending(&pending_path, &invalid_pending)
            .required("legacy pending version must migrate");
        let migrated = fs::read_to_string(&pending_path).required("read migrated pending");
        let migrated: PendingState =
            serde_json::from_str(&migrated).required("parse migrated pending");
        assert_eq!(migrated.version, PENDING_VERSION);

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
    fn read_pending_accepts_v1_and_v2_and_migrates_to_v3() {
        let root = test_path("pending-legacy-migration");
        fs::create_dir_all(&root).required("create test directory");
        let pending_path = root.join("pending.json");
        for legacy_version in [1] {
            let mut pending = sample_pending();
            pending.version = legacy_version;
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

            let (migrated, existed) =
                read_pending(&pending_path, sample_pending()).required("read legacy pending");
            assert!(existed);
            assert_eq!(migrated.version, PENDING_VERSION);
            assert!(migrated.chunk_ownership.is_none());
            assert_eq!(migrated.changelists["default"].files.len(), 1);
            assert!(migrated.changelists["second"].files.is_empty());

            write_pending(&pending_path, &migrated).required("write migrated pending");
            let stored = fs::read_to_string(&pending_path).required("read migrated pending");
            let stored: PendingState =
                serde_json::from_str(&stored).required("parse migrated pending");
            assert_eq!(stored.version, PENDING_VERSION);
        }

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
        let (upgraded, existed) =
            read_pending(&pending_path, sample_pending()).required("read named v2 pending");
        assert!(existed);
        assert_eq!(upgraded.version, PENDING_VERSION);
        assert_eq!(upgraded.changelists["default"].files.len(), 1);
        assert_eq!(upgraded.changelists["second"].files.len(), 1);
        write_pending(&pending_path, &upgraded).required("write upgraded v2 pending");
        let stored = fs::read_to_string(&pending_path).required("read upgraded v2 pending");
        let stored: PendingState =
            serde_json::from_str(&stored).required("parse upgraded v2 pending");
        assert_eq!(stored.version, PENDING_VERSION);
        assert_eq!(stored.changelists["second"].files.len(), 1);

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
