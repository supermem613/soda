use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_engine::{rel_repo_path, ChangeKind, GitRepository, GitRepositoryError};
use crate::sidecar::PendingState;
use crate::undo::{
    assert_native_ownership_fields, hash_snapshot_entries, pin_image, validate_archive_path,
    write_recovery_image, ImageEntry, SnapshotHashEntry, SnapshotManifest, UndoError,
};
pub(crate) use crate::undo::{
    assert_snapshot_ownership_supported, assert_workspace_ownership_supported, canonical_json_bytes,
};
use serde_json::{Map, Value};

const WORKSPACE_PREFIX: &str = "workspace/";
const WORKTREE_PREFIX: &str = "worktree/";
const WORKTREE_DELETED_PREFIX: &str = "worktree-deleted/";
const SIDEQUESTS_FILE: &str = "sidequests.json";
const SIDEQUESTS_VERSION: u64 = 2;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotEntry {
    pub name: String,
    pub source_path: PathBuf,
}

#[derive(Debug)]
pub enum SnapshotCaptureError {
    Io { path: PathBuf, source: io::Error },
    NonUtf8Path { path: PathBuf },
    Sidequests { path: PathBuf, reason: String },
    Ownership(String),
    Git(GitRepositoryError),
    Undo(UndoError),
}

impl fmt::Display for SnapshotCaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(
                    formatter,
                    "could not capture snapshot path {}: {source}",
                    path.display()
                )
            }
            Self::NonUtf8Path { path } => {
                write!(
                    formatter,
                    "snapshot path is not valid UTF-8: {}",
                    path.display()
                )
            }
            Self::Sidequests { path, reason } => {
                write!(
                    formatter,
                    "could not read sidequest registry {}: {reason}",
                    path.display()
                )
            }
            Self::Ownership(reason) => formatter.write_str(reason),
            Self::Git(error) => error.fmt(formatter),
            Self::Undo(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SnapshotCaptureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Git(error) => Some(error),
            Self::Undo(error) => Some(error),
            Self::NonUtf8Path { .. } | Self::Sidequests { .. } | Self::Ownership(_) => None,
        }
    }
}

impl From<UndoError> for SnapshotCaptureError {
    fn from(error: UndoError) -> Self {
        Self::Undo(error)
    }
}

pub struct SnapshotCaptureInput<'a> {
    pub workspace_root: &'a Path,
    pub repo_root: &'a Path,
    pub worktree: &'a str,
    pub head: Option<&'a str>,
    pub ref_name: Option<&'a str>,
    pub created_at: &'a str,
    pub pending: &'a PendingState,
    pub sidequests_json: &'a [u8],
    pub state_info: Option<&'a str>,
}

// Lifecycle writers must not transport typed state through the older whole-file/chunk model.
pub(crate) fn assert_native_ownership_supported(pending: &PendingState) -> Result<(), String> {
    assert_native_ownership_fields(pending.ownership.is_some(), pending.transition.is_some())
}

pub(crate) fn assert_typed_snapshot_ownership_supported(
    pending: &PendingState,
) -> Result<(), String> {
    if pending.transition.is_some() {
        return Err(
            "native typed ownership support is required for this snapshot: an ownership transition is still pending"
                .to_owned(),
        );
    }
    if let Some(ownership) = &pending.ownership {
        for (path, checkpoint) in ownership {
            if matches!(
                checkpoint,
                crate::sidecar::OwnershipCheckpoint::UnresolvedFile(_)
            ) {
                return Err(format!(
                    "native typed ownership support is required for this snapshot: unresolved-file checkpoint for {path}"
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn assert_native_ownership_before_context(repo_root: &Path) -> Result<(), String> {
    if let Some(context) = crate::workspace_init::resolve_diagnostic_repository_context(repo_root)
        .map_err(|error| error.to_string())?
    {
        assert_workspace_ownership_supported(context.paths.root())?;
    }
    Ok(())
}

pub(crate) fn assert_native_ownership_for_repository(
    repository: &crate::git_engine::GitRepository,
) -> Result<(), String> {
    let _sample = crate::perf::sample("runtime:check-ownership");
    let context =
        crate::workspace_init::resolve_diagnostic_repository_context_with_repository(repository)
            .map_err(|error| error.to_string())?;
    assert_workspace_ownership_supported(context.paths.root())
}

pub(crate) fn assert_workspace_typed_snapshot_supported(
    workspace_root: &Path,
) -> Result<(), String> {
    let worktrees = workspace_root.join("worktrees");
    let entries = match fs::read_dir(&worktrees) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect {}: {error}", worktrees.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir()
        {
            continue;
        }
        for name in ["pending.json", "carry-journal.json"] {
            assert_typed_snapshot_file_supported(&entry.path().join(name), true)?;
        }
    }
    Ok(())
}

fn assert_typed_snapshot_file_supported(path: &Path, optional: bool) -> Result<(), String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
    if path
        .file_name()
        .is_some_and(|name| name == "carry-journal.json")
    {
        if let Some(pending) = value.get("pending") {
            let pending: PendingState = serde_json::from_value(pending.clone())
                .map_err(|error| format!("{}:pending: {error}", path.display()))?;
            assert_typed_snapshot_ownership_supported(&pending)
                .map_err(|error| format!("{}:pending: {error}", path.display()))?;
        }
    } else {
        let pending: PendingState = serde_json::from_value(value)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        assert_typed_snapshot_ownership_supported(&pending)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

pub fn read_scoped_sidequests(
    sidequests_path: impl AsRef<Path>,
    repo_root: impl AsRef<Path>,
) -> Result<Vec<u8>, SnapshotCaptureError> {
    read_scoped_sidequests_with_options(
        sidequests_path.as_ref(),
        repo_root.as_ref(),
        crate::locks::LockOptions::default(),
    )
}

fn read_scoped_sidequests_with_options(
    sidequests_path: &Path,
    repo_root: &Path,
    options: crate::locks::LockOptions,
) -> Result<Vec<u8>, SnapshotCaptureError> {
    let parent = sidequests_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match fs::symlink_metadata(parent) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return serialize_scoped_sidequests(&Map::new(), sidequests_path);
        }
        Err(source) => return Err(io_error(sidequests_path, source)),
    }
    let resource = crate::locks::LockResource::for_target_file(sidequests_path);
    crate::locks::run_guarded_resource(&resource, options, || {
        read_scoped_sidequests_unlocked(sidequests_path, repo_root)
    })
    .map_err(|error| match error {
        crate::locks::GuardedError::Operation(inner) => inner,
        other => SnapshotCaptureError::Sidequests {
            path: sidequests_path.to_path_buf(),
            reason: other.to_string(),
        },
    })
}

fn read_scoped_sidequests_unlocked(
    sidequests_path: &Path,
    repo_root: &Path,
) -> Result<Vec<u8>, SnapshotCaptureError> {
    let bytes = match fs::read(sidequests_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return serialize_scoped_sidequests(&Map::new(), sidequests_path);
        }
        Err(source) => return Err(io_error(sidequests_path, source)),
    };
    let registry = parse_sidequests_registry(sidequests_path, &bytes)?;
    let mut scoped = Map::new();
    for (name, entry) in registry {
        let entry_object = entry
            .as_object()
            .ok_or_else(|| SnapshotCaptureError::Sidequests {
                path: sidequests_path.to_path_buf(),
                reason: format!("entry {name:?} must be a JSON object"),
            })?;
        let entry_repo_root = entry_object
            .get("repoRoot")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| SnapshotCaptureError::Sidequests {
                path: sidequests_path.to_path_buf(),
                reason: format!("entry {name:?} is missing a non-empty repoRoot"),
            })?;
        if same_path(Path::new(entry_repo_root), repo_root) {
            scoped.insert(name, entry);
        }
    }
    serialize_scoped_sidequests(&scoped, sidequests_path)
}

fn parse_sidequests_registry(
    path: &Path,
    bytes: &[u8],
) -> Result<Map<String, Value>, SnapshotCaptureError> {
    let parsed: Value =
        serde_json::from_slice(bytes).map_err(|error| SnapshotCaptureError::Sidequests {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| SnapshotCaptureError::Sidequests {
            path: path.to_path_buf(),
            reason: "registry must be a JSON object".to_owned(),
        })?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| SnapshotCaptureError::Sidequests {
            path: path.to_path_buf(),
            reason: "registry version must be an integer".to_owned(),
        })?;
    if version != SIDEQUESTS_VERSION {
        return Err(SnapshotCaptureError::Sidequests {
            path: path.to_path_buf(),
            reason: format!(
                "registry version {version} is unsupported; expected {SIDEQUESTS_VERSION}"
            ),
        });
    }
    let Some(sidequests) = object.get("sidequests") else {
        return Ok(Map::new());
    };
    let sidequests = sidequests
        .as_object()
        .ok_or_else(|| SnapshotCaptureError::Sidequests {
            path: path.to_path_buf(),
            reason: "registry sidequests must be a JSON object".to_owned(),
        })?;
    Ok(sidequests.clone())
}

fn serialize_scoped_sidequests(
    sidequests: &Map<String, Value>,
    path: &Path,
) -> Result<Vec<u8>, SnapshotCaptureError> {
    let value = serde_json::json!({
        "version": SIDEQUESTS_VERSION,
        "sidequests": sidequests,
    });
    let mut bytes =
        serde_json::to_vec_pretty(&value).map_err(|error| SnapshotCaptureError::Sidequests {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

pub fn collect_workspace_entries(
    workspace_root: impl AsRef<Path>,
) -> Result<Vec<SnapshotEntry>, SnapshotCaptureError> {
    let workspace_root = workspace_root.as_ref();
    if !workspace_root.exists() {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();
    walk_workspace(workspace_root, "", &mut entries)?;
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

pub fn collect_pending_worktree_entries(
    repo_root: impl AsRef<Path>,
    pending: &PendingState,
) -> Result<Vec<SnapshotEntry>, SnapshotCaptureError> {
    let repo_root = repo_root.as_ref();
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let mut entries = Vec::new();

    for changelist in pending.changelists.values() {
        for file in &changelist.files {
            if file.action == "delete" || file.action == crate::remove_ops::UNTRACK_ACTION {
                continue;
            }

            let declared = PathBuf::from(&file.workspace_path);
            let source_path = if declared.is_absolute() || declared.exists() {
                declared
            } else {
                repo_root.join(declared)
            };
            if !source_path.exists() {
                continue;
            }

            let canonical_path =
                fs::canonicalize(&source_path).map_err(|source| io_error(&source_path, source))?;
            let Ok(relative) = canonical_path.strip_prefix(&canonical_root) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                continue;
            }
            let relative = slash_path(relative)?;
            if relative.is_empty() || relative == "." {
                continue;
            }
            entries.push(SnapshotEntry {
                name: format!("{WORKTREE_PREFIX}{relative}"),
                source_path: canonical_path,
            });
        }
    }

    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

pub fn capture_snapshot(
    snapshot_dir: impl AsRef<Path>,
    input: &SnapshotCaptureInput<'_>,
) -> Result<SnapshotManifest, SnapshotCaptureError> {
    capture_snapshot_with_worktree_filter(snapshot_dir, input, None, &CaptureReuse::default())
}

pub fn capture_snapshot_scoped(
    snapshot_dir: impl AsRef<Path>,
    input: &SnapshotCaptureInput<'_>,
    worktree_paths: &[String],
) -> Result<SnapshotManifest, SnapshotCaptureError> {
    capture_snapshot_with_worktree_filter(
        snapshot_dir,
        input,
        Some(worktree_paths),
        &CaptureReuse::default(),
    )
}

/// A file whose bytes the caller already read.
pub(crate) struct KnownFile {
    pub(crate) bytes: Vec<u8>,
    /// Metadata from just before the read. A later difference forces a new read.
    pub(crate) metadata: fs::Metadata,
    /// Id of the content that the operation commits for this file.
    pub(crate) committed: git2::Oid,
}

impl KnownFile {
    fn is_current(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|now| {
            now.is_file()
                && now.len() == self.metadata.len()
                && matches!(
                    (now.modified(), self.metadata.modified()),
                    (Ok(now), Ok(then)) if now == then
                )
        })
    }
}

/// Work that a capture can reuse from the operation that it records.
#[derive(Default)]
pub(crate) struct CaptureReuse<'a> {
    pub(crate) files: Option<&'a BTreeMap<String, KnownFile>>,
    /// The image of the same operation from before the change.
    pub(crate) base: Option<&'a Path>,
    /// Unchanged files to include in a full capture. A saved state of a submit lists the submitted
    /// files, so a comparison with it needs the same files.
    pub also: &'a [String],
}

pub(crate) fn capture_snapshot_reusing(
    snapshot_dir: &Path,
    input: &SnapshotCaptureInput<'_>,
    worktree_paths: Option<&[String]>,
    reuse: &CaptureReuse<'_>,
) -> Result<SnapshotManifest, SnapshotCaptureError> {
    capture_snapshot_with_worktree_filter(snapshot_dir, input, worktree_paths, reuse)
}

fn capture_snapshot_with_worktree_filter(
    snapshot_dir: impl AsRef<Path>,
    input: &SnapshotCaptureInput<'_>,
    worktree_paths: Option<&[String]>,
    reuse: &CaptureReuse<'_>,
) -> Result<SnapshotManifest, SnapshotCaptureError> {
    assert_typed_snapshot_ownership_supported(input.pending)
        .map_err(SnapshotCaptureError::Ownership)?;
    assert_workspace_typed_snapshot_supported(input.workspace_root)
        .map_err(SnapshotCaptureError::Ownership)?;
    let snapshot_dir = snapshot_dir.as_ref();
    if snapshot_dir.is_dir() {
        fs::remove_dir_all(snapshot_dir).map_err(|source| io_error(snapshot_dir, source))?;
    }

    let mut phases = crate::perf::Steps::start("snapshot:collect");
    let workspace_entries = collect_workspace_entries(input.workspace_root)?;
    let mut worktree_entries = BTreeMap::new();
    let mut deleted_worktree_files = Vec::new();
    let listed_paths = worktree_paths.or((!reuse.also.is_empty()).then_some(reuse.also));
    if let Some(worktree_paths) = listed_paths {
        /* WHY: Scoped callers already enumerate every worktree path to capture; skipping
        collect_native_worktree_entries avoids a full-repository git status scan per snapshot. */
        if !worktree_paths.is_empty() {
            let check_case_on_disk = cfg!(any(windows, target_os = "macos"));
            let canonical_root = if check_case_on_disk {
                Some(
                    fs::canonicalize(input.repo_root)
                        .map_err(|source| io_error(input.repo_root, source))?,
                )
            } else {
                None
            };
            let worktree_paths = worktree_paths
                .iter()
                .map(|path| normalize_status_path(input.repo_root, path))
                .collect::<Vec<_>>();
            let mut unique_paths = BTreeSet::new();
            for path in &worktree_paths {
                validate_archive_path(path)?;
                unique_paths.insert(path.as_str());
            }
            let unique_paths = unique_paths.into_iter().collect::<Vec<_>>();
            let present = crate::parallel::map_ordered(&unique_paths, |path| {
                let source_path = input.repo_root.join(path);
                if reuse.known(path, &source_path).is_some() {
                    return Some(true);
                }
                match fs::metadata(&source_path) {
                    Ok(metadata) if metadata.is_file() => {
                        Some(canonical_root.as_deref().is_none_or(|canonical_root| {
                            // WHY: On case-insensitive filesystems, verify the exact on-disk relative path matches.
                            fs::canonicalize(&source_path)
                                .ok()
                                .and_then(|canonical| {
                                    canonical
                                        .strip_prefix(canonical_root)
                                        .ok()
                                        .and_then(|rel| slash_path(rel).ok())
                                })
                                .is_some_and(|actual| actual == *path)
                        }))
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Some(false),
                    Ok(_) | Err(_) => None,
                }
            });
            for (path, present) in unique_paths.into_iter().zip(present) {
                match present {
                    Some(true) => {
                        let name = format!("{WORKTREE_PREFIX}{path}");
                        worktree_entries.insert(
                            name.clone(),
                            SnapshotEntry {
                                name,
                                source_path: input.repo_root.join(path),
                            },
                        );
                    }
                    Some(false) => deleted_worktree_files.push(path.to_owned()),
                    None => {}
                }
            }
        }
    }
    if worktree_paths.is_none() {
        let (native_worktree_entries, native_deleted) =
            collect_native_worktree_entries(input.repo_root)?;
        deleted_worktree_files.extend(native_deleted);
        deleted_worktree_files.sort();
        deleted_worktree_files.dedup();
        let pending_worktree_entries =
            collect_pending_worktree_entries(input.repo_root, input.pending)?;
        for entry in native_worktree_entries
            .into_iter()
            .chain(pending_worktree_entries)
        {
            worktree_entries.entry(entry.name.clone()).or_insert(entry);
        }
    }
    deleted_worktree_files
        .retain(|relative| !worktree_entries.contains_key(&format!("{WORKTREE_PREFIX}{relative}")));
    phases.next("snapshot:read");
    let state_info = input.state_info.map(str::to_owned).unwrap_or_else(|| {
        let streams = workspace_entries
            .iter()
            .find(|entry| entry.name == format!("{WORKSPACE_PREFIX}streams.json"))
            .and_then(|entry| fs::read(&entry.source_path).ok());
        default_state_info(
            input.worktree,
            input.head,
            input.ref_name,
            streams.as_deref(),
        )
    });
    let sources = workspace_entries
        .into_iter()
        .chain(worktree_entries.into_values())
        .collect::<Vec<_>>();
    let loaded = crate::parallel::map_ordered(&sources, |entry| load_entry(input, reuse, entry));
    phases.next("snapshot:write");
    let mut read_bytes = 0;
    let mut hash_entries = Vec::new();
    let mut entries = Vec::new();
    for (source, loaded) in sources.iter().zip(loaded) {
        let Some((entry, hash_bytes)) = loaded? else {
            continue;
        };
        hash_entries.push(SnapshotHashEntry::new(source.name.clone(), hash_bytes));
        read_bytes += entry.len();
        entries.push(entry);
    }
    crate::perf::event("snapshot:files", entries.len());
    crate::perf::event("snapshot:bytes", read_bytes);
    for relative in &deleted_worktree_files {
        hash_entries.push(SnapshotHashEntry::new(
            format!("{WORKTREE_DELETED_PREFIX}{relative}"),
            Vec::new(),
        ));
    }
    // A preview writes outside the workspace, so it must not add refs to the repository.
    let head_commit = if snapshot_dir.starts_with(input.workspace_root) {
        mark_committed_entries(input, reuse, &mut entries)?
    } else {
        None
    };
    // Callers without a profile pass empty bytes to exclude registry state.
    if !input.sidequests_json.is_empty() {
        entries.push(ImageEntry::new(
            SIDEQUESTS_FILE.to_owned(),
            Cow::Borrowed(input.sidequests_json),
        )?);
    }
    let references = |prefix: &str| {
        let mut references = entries
            .iter()
            .map(|entry| entry.reference(snapshot_dir))
            .filter(|reference| reference.rel.starts_with(prefix))
            .collect::<Vec<_>>();
        references.sort_by(|left, right| left.rel.cmp(&right.rel));
        references
    };
    let manifest = SnapshotManifest {
        version: crate::undo::SNAPSHOT_VERSION,
        kind: crate::undo::SNAPSHOT_KIND.to_owned(),
        created_at: input.created_at.to_owned(),
        repo_root: input.repo_root.to_string_lossy().into_owned(),
        worktree: input.worktree.to_owned(),
        head: input.head.map(str::to_owned),
        ref_name: input.ref_name.map(str::to_owned),
        state_hash: hash_snapshot_entries(hash_entries, Some(&state_info)),
        workspace_files: references(WORKSPACE_PREFIX),
        worktree_files: references(WORKTREE_PREFIX),
        deleted_worktree_files,
        sidequests: references(SIDEQUESTS_FILE),
    };
    // Pin first: an image must never name a commit that Git may already have removed.
    let commit = head_commit.as_ref().map(|(_, commit)| *commit);
    if let Some((repository, commit)) = &head_commit {
        pin_image(repository, snapshot_dir, *commit)?;
    }
    write_recovery_image(snapshot_dir, &manifest, &entries, reuse.base, commit)?;
    Ok(manifest)
}

impl CaptureReuse<'_> {
    fn known(&self, path: &str, source: &Path) -> Option<&KnownFile> {
        self.files?
            .get(path)
            .filter(|known| known.is_current(source))
    }
}

/// Saves the state of the workspace for undo.
pub(crate) fn capture_history_snapshot(
    context: &crate::workspace_init::WorkspaceContext,
    pending: &PendingState,
    snapshot_dir: &Path,
    recorded_at: &str,
    worktree_paths: Option<&[String]>,
    reuse: &CaptureReuse<'_>,
) -> Result<crate::undo::UndoSnapshotRef, String> {
    // The after state of a submit must name the commit that the submit created.
    let (head, ref_name) = context
        .repository
        .current_head()
        .map_err(|error| error.to_string())?;
    let sidequests_json = match context
        .profile_dir
        .as_ref()
        .map_err(|error| error.to_string())?
    {
        Some(profile_dir) => {
            let sidequests_path = profile_dir.join("sidequests.json");
            read_scoped_sidequests(&sidequests_path, &context.repo_root)
                .map_err(|error| error.to_string())?
        }
        None => Vec::new(),
    };
    let input = SnapshotCaptureInput {
        workspace_root: &context.store.workspace_root(),
        repo_root: &context.repo_root,
        worktree: &context.worktree,
        head: head.as_deref(),
        ref_name: ref_name.as_deref(),
        created_at: recorded_at,
        pending,
        sidequests_json: &sidequests_json,
        state_info: None,
    };
    let manifest = capture_snapshot_reusing(snapshot_dir, &input, worktree_paths, reuse)
        .map_err(|error| error.to_string())?;
    let rel = snapshot_dir
        .file_name()
        .ok_or_else(|| {
            format!(
                "undo snapshot path has no event component: {}",
                snapshot_dir.display()
            )
        })?
        .to_string_lossy()
        .into_owned();
    Ok(crate::undo::UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel,
        state_hash: manifest.state_hash,
    })
}

/// Marks the entries whose exact bytes a commit holds. Returns the commit that this image must
/// protect with its own ref.
///
/// INVARIANT: The commit that a saved state returns to always has a ref, from this image or from
/// its pair. A later command can remove that commit from every branch. Only that commit, or the
/// one that the operation is about to create, can supply content. Git can remove other objects.
fn mark_committed_entries(
    input: &SnapshotCaptureInput<'_>,
    reuse: &CaptureReuse<'_>,
    entries: &mut [ImageEntry<'_>],
) -> Result<Option<(git2::Repository, git2::Oid)>, SnapshotCaptureError> {
    if let (Some(files), None) = (reuse.files, reuse.base) {
        for entry in entries.iter_mut() {
            entry.in_git = entry
                .rel()
                .strip_prefix(WORKTREE_PREFIX)
                .and_then(|path| files.get(path))
                .is_some_and(|known| known.committed == entry.id());
        }
        // The after image protects the new commit and, through it, the current one.
        return Ok(None);
    }
    let Some(commit) = input.head.and_then(|head| head.parse::<git2::Oid>().ok()) else {
        return Ok(None);
    };
    let Ok(repository) = git2::Repository::discover(input.repo_root) else {
        return Ok(None);
    };
    let Ok(tree) = repository
        .find_commit(commit)
        .and_then(|commit| commit.tree())
    else {
        return Ok(None);
    };
    for entry in entries.iter_mut() {
        entry.in_git = entry
            .rel()
            .strip_prefix(WORKTREE_PREFIX)
            .and_then(|path| tree.get_path(Path::new(path)).ok())
            .is_some_and(|saved| saved.id() == entry.id());
    }
    drop(tree);
    if let Some(base) = reuse.base {
        let before = crate::undo::read_snapshot_manifest(base)?
            .head
            .and_then(|head| head.parse::<git2::Oid>().ok());
        if reuse.files.is_none() && before == Some(commit) {
            return Ok(None);
        }
        if let Some(before) = before {
            if !crate::undo::protects(&repository, commit, before) {
                pin_image(&repository, base, before)?;
            }
        }
    }
    Ok(Some((repository, commit)))
}

/// Reads one entry and returns it with the bytes that the state hash covers. A source that
/// disappeared after collection returns `None`.
fn load_entry<'a>(
    input: &SnapshotCaptureInput<'_>,
    reuse: &'a CaptureReuse<'_>,
    entry: &SnapshotEntry,
) -> Result<Option<(ImageEntry<'a>, Vec<u8>)>, SnapshotCaptureError> {
    let known = entry
        .name
        .strip_prefix(WORKTREE_PREFIX)
        .and_then(|path| reuse.known(path, &entry.source_path));
    let bytes = match known {
        Some(known) => Cow::Borrowed(known.bytes.as_slice()),
        None => match fs::read(&entry.source_path) {
            Ok(bytes) => Cow::Owned(bytes),
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(&entry.source_path, source)),
        },
    };
    let is_pending = entry.name
        == format!(
            "{WORKSPACE_PREFIX}worktrees/{}/pending.json",
            input.worktree
        );
    let bytes = if is_pending {
        Cow::Owned(
            snapshot_pending_bytes(&bytes, input.repo_root)
                .map_err(|source| io_error(&entry.source_path, source))?,
        )
    } else {
        bytes
    };
    let hash_bytes = state_hash_bytes(&entry.name, &bytes, input.worktree, input.repo_root)
        .map_err(|source| io_error(&entry.source_path, source))?;
    Ok(Some((
        ImageEntry::new(entry.name.clone(), bytes)?,
        hash_bytes,
    )))
}

fn snapshot_pending_bytes(bytes: &[u8], repo_root: &Path) -> Result<Vec<u8>, io::Error> {
    let mut value: Value = serde_json::from_slice(bytes)?;
    let changes = value["changelists"].as_object_mut().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "pending changelists must be an object",
        )
    })?;
    let mut changed = false;
    for change in changes.values_mut() {
        let files = change["files"].as_array_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "pending files must be an array")
        })?;
        for file in files {
            let path = file["workspacePath"].as_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "pending workspacePath must be a string",
                )
            })?;
            let normalized = if Path::new(path).is_absolute() {
                rel_repo_path(Path::new(path), repo_root)
            } else {
                path.replace('\\', "/")
            };
            if normalized != path {
                file["workspacePath"] = Value::String(normalized);
                changed = true;
            }
        }
    }
    if changed {
        serde_json::to_vec_pretty(&value).map_err(io::Error::other)
    } else {
        Ok(bytes.to_vec())
    }
}

fn snapshot_pending_hash_bytes(bytes: &[u8], repo_root: &Path) -> Result<Vec<u8>, io::Error> {
    let mut value: Value = serde_json::from_slice(bytes)?;
    let changes = value["changelists"].as_object_mut().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "pending changelists must be an object",
        )
    })?;
    for change in changes.values_mut() {
        let files = change["files"].as_array_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "pending files must be an array")
        })?;
        for file in files {
            let path = file["workspacePath"].as_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "pending workspacePath must be a string",
                )
            })?;
            let declared = Path::new(path);
            if !declared.is_absolute() {
                // The oracle resolves pending paths before hashing, while snapshots stay relative.
                let absolute = repo_root.join(declared).to_string_lossy().into_owned();
                #[cfg(windows)]
                let absolute = absolute.replace('/', "\\");
                file["workspacePath"] = Value::String(absolute);
            }
        }
    }
    serde_json::to_vec(&value).map_err(io::Error::other)
}

fn default_state_info(
    worktree: &str,
    head: Option<&str>,
    ref_name: Option<&str>,
    streams: Option<&[u8]>,
) -> String {
    let state = serde_json::json!({
        "worktree": worktree,
        "head": head,
        "ref": ref_name,
        "streams": streams.map_or_else(|| serde_json::json!({}), canonical_json_value),
    });
    let mut canonical = String::new();
    crate::undo::append_canonical_json(&state, &mut canonical);
    canonical
}

/// Returns the bytes that the state hash covers for one saved entry.
fn state_hash_bytes(
    name: &str,
    bytes: &[u8],
    worktree: &str,
    repo_root: &Path,
) -> Result<Vec<u8>, io::Error> {
    if name == format!("{WORKSPACE_PREFIX}worktrees/{worktree}/pending.json") {
        snapshot_pending_hash_bytes(bytes, repo_root)
    } else if name == format!("{WORKSPACE_PREFIX}streams.json") {
        Ok(canonical_json_bytes(bytes))
    } else {
        Ok(bytes.to_vec())
    }
}

/// Computes the state hash of a saved snapshot again from its content.
pub(crate) fn recorded_state_hash(
    manifest: &SnapshotManifest,
    saved: &BTreeMap<String, Vec<u8>>,
) -> Result<String, io::Error> {
    let mut entries = Vec::new();
    for (name, bytes) in saved.iter().filter(|(name, _)| *name != SIDEQUESTS_FILE) {
        let bytes = state_hash_bytes(
            name,
            bytes,
            &manifest.worktree,
            Path::new(&manifest.repo_root),
        )?;
        entries.push(SnapshotHashEntry::new(name.clone(), bytes));
    }
    for relative in &manifest.deleted_worktree_files {
        entries.push(SnapshotHashEntry::new(
            format!("{WORKTREE_DELETED_PREFIX}{relative}"),
            Vec::new(),
        ));
    }
    let streams = saved.get(&format!("{WORKSPACE_PREFIX}streams.json"));
    let state = default_state_info(
        &manifest.worktree,
        manifest.head.as_deref(),
        manifest.ref_name.as_deref(),
        streams.map(Vec::as_slice),
    );
    Ok(hash_snapshot_entries(entries, Some(&state)))
}

fn canonical_json_value(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|_| serde_json::json!({}))
}

fn collect_native_worktree_entries(
    repo_root: &Path,
) -> Result<(Vec<SnapshotEntry>, Vec<String>), SnapshotCaptureError> {
    let repository = match GitRepository::discover(repo_root) {
        Ok(repository) => repository,
        Err(GitRepositoryError::Discover(details)) if details.code == "NotFound" => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => return Err(SnapshotCaptureError::Git(error)),
    };
    let Some(worktree_root) = repository.info().worktree.as_deref() else {
        return Ok((Vec::new(), Vec::new()));
    };
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let canonical_worktree =
        fs::canonicalize(worktree_root).map_err(|source| io_error(worktree_root, source))?;
    if canonical_root != canonical_worktree {
        return Ok((Vec::new(), Vec::new()));
    }

    let mut entries = Vec::new();
    let mut deleted = Vec::new();
    for status in repository
        .worktree_status()
        .map_err(SnapshotCaptureError::Git)?
    {
        let has_deleted = status
            .staged
            .iter()
            .chain(status.worktree.iter())
            .any(|kind| *kind == ChangeKind::Deleted);
        let has_present_change = status
            .staged
            .iter()
            .chain(status.worktree.iter())
            .any(|kind| {
                matches!(
                    kind,
                    ChangeKind::New
                        | ChangeKind::Modified
                        | ChangeKind::Renamed
                        | ChangeKind::TypeChanged
                )
            });
        let status_path = normalize_status_path(repo_root, &status.path);
        validate_archive_path(&status_path)?;
        let source_path = repo_root.join(&status_path);
        if has_present_change && source_path.is_file() {
            entries.push(SnapshotEntry {
                name: format!("{WORKTREE_PREFIX}{status_path}"),
                source_path,
            });
        } else if has_deleted {
            deleted.push(status_path);
        }
    }

    entries.sort_by(|left, right| left.name.cmp(&right.name));
    deleted.sort();
    deleted.dedup();
    Ok((entries, deleted))
}

fn normalize_status_path(repo_root: &Path, status_path: &str) -> String {
    let path = Path::new(status_path);
    if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        status_path.replace('\\', "/")
    }
}

fn walk_workspace(
    directory: &Path,
    prefix: &str,
    output: &mut Vec<SnapshotEntry>,
) -> Result<(), SnapshotCaptureError> {
    let mut children = fs::read_dir(directory)
        .map_err(|source| io_error(directory, source))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(directory, source))?;
    children.sort_by_key(|entry| entry.file_name());

    for entry in children {
        let name =
            entry
                .file_name()
                .into_string()
                .map_err(|name| SnapshotCaptureError::NonUtf8Path {
                    path: directory.join(name),
                })?;
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let source_path = directory.join(&name);
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&source_path, source))?;
        if file_type.is_dir() {
            if !is_excluded_directory(&name) {
                walk_workspace(&source_path, &relative, output)?;
            }
        } else if file_type.is_file() && !is_excluded_file(&name, &relative) {
            output.push(SnapshotEntry {
                name: format!("{WORKSPACE_PREFIX}{relative}"),
                source_path,
            });
        }
    }
    Ok(())
}

fn is_excluded_directory(name: &str) -> bool {
    matches!(
        name,
        "aborted-conflicts"
            | "damaged-state"
            | "journal"
            | "carry-guard"
            | "git-hooks"
            | "vdiff"
            | "locks"
            | "perf"
    )
}

fn is_excluded_file(name: &str, relative: &str) -> bool {
    matches!(
        name,
        "journal"
            | "carry-guard"
            | "git-hooks"
            | "vdiff"
            | "perf"
            | "meta.json"
            | "repo-id"
            | ".lock"
            | "state.json"
            | "resolution-cache.json"
            | "scratch.idx"
    ) || name.ends_with(".lock")
        || name.ends_with(".lock.owner")
        || relative.split('/').any(|part| part == "carry-guard")
}

fn slash_path(path: &Path) -> Result<String, SnapshotCaptureError> {
    let value = path
        .to_str()
        .ok_or_else(|| SnapshotCaptureError::NonUtf8Path {
            path: path.to_path_buf(),
        })?;
    Ok(value.replace('\\', "/"))
}

fn io_error(path: &Path, source: io::Error) -> SnapshotCaptureError {
    SnapshotCaptureError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        capture_snapshot, collect_pending_worktree_entries, collect_workspace_entries,
        normalize_status_path, read_scoped_sidequests, snapshot_pending_bytes,
        snapshot_pending_hash_bytes, SnapshotCaptureInput,
    };
    use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
    use crate::test_support::Required;
    use crate::undo::{read_snapshot_manifest, RecoveryPayload};
    use git2::{Repository, Signature};
    use indexmap::IndexMap;
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_root(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = PathBuf::from("target").join("snapshot-tests").join(format!(
            "{name}-{}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).required("create test root");
        root
    }

    fn read_payload(image: &Path, rel: &str) -> Vec<u8> {
        RecoveryPayload::open(image)
            .required("open image")
            .read(rel)
            .required("read payload")
    }

    #[test]
    fn status_paths_are_relative_archive_paths() {
        assert_eq!(
            normalize_status_path(Path::new("repo"), r"src\main.rs"),
            "src/main.rs"
        );
        #[cfg(windows)]
        assert_eq!(
            normalize_status_path(
                Path::new(r"C:\Users\Example\repo"),
                r"c:\users\example\repo\src\main.rs"
            ),
            "src/main.rs"
        );
        #[cfg(not(windows))]
        assert_eq!(
            normalize_status_path(
                Path::new("/home/example/repo"),
                "/home/example/repo/src/main.rs"
            ),
            "src/main.rs"
        );
    }

    #[test]
    fn pending_snapshot_keeps_relative_paths_but_hashes_absolute_paths() {
        let root = test_root("pending-hash-paths")
            .canonicalize()
            .required("canonicalize test root");
        let bytes = br#"{"version":3,"changelists":{"default":{"files":[{"workspacePath":"tracked.txt"}]}}}"#;

        let snapshot = snapshot_pending_bytes(bytes, &root).required("normalize snapshot paths");
        let snapshot: Value =
            serde_json::from_slice(&snapshot).required("parse snapshot pending state");
        assert_eq!(
            snapshot["changelists"]["default"]["files"][0]["workspacePath"],
            "tracked.txt"
        );

        let hash = snapshot_pending_hash_bytes(
            &serde_json::to_vec(&snapshot).required("serialize snapshot pending state"),
            &root,
        )
        .required("resolve hash paths");
        let hash: Value = serde_json::from_slice(&hash).required("parse pending hash state");
        let expected = root.join("tracked.txt").to_string_lossy().into_owned();
        #[cfg(windows)]
        let expected = expected.replace('/', "\\");
        assert_eq!(
            hash["changelists"]["default"]["files"][0]["workspacePath"],
            expected
        );
    }

    #[test]
    fn workspace_entries_are_sorted_and_exclude_undo_bookkeeping() {
        let root = test_root("workspace-entries");
        fs::create_dir_all(root.join("nested")).required("create nested workspace");
        fs::create_dir_all(root.join("journal")).required("create journal");
        fs::create_dir_all(root.join("carry-guard")).required("create carry guard");
        fs::write(root.join("z.json"), b"z").required("write z");
        fs::write(root.join("nested").join("a.json"), b"a").required("write a");
        fs::write(root.join("journal").join("segment-1"), b"journal").required("write journal");
        fs::write(root.join("meta.json"), b"meta").required("write meta");

        let entries = collect_workspace_entries(&root).required("collect workspace entries");

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["workspace/nested/a.json", "workspace/z.json"]
        );
    }

    #[test]
    fn pending_entries_skip_deletes_missing_files_and_paths_outside_repo() {
        let root = test_root("pending-entries");
        let inside = root.join("src").join("main.rs");
        fs::create_dir_all(inside.parent().required("main parent")).required("create main parent");
        fs::write(&inside, b"main").required("write main");
        let pending = PendingState {
            version: 2,
            changelists: IndexMap::from([(
                "default".to_owned(),
                PendingChangelist {
                    description: "test".to_owned(),
                    files: vec![
                        OpenedFile {
                            workspace_path: inside.to_string_lossy().into_owned(),
                            depot_path: "//depot/src/main.rs".to_owned(),
                            action: "edit".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                            moved_from: None,
                        },
                        OpenedFile {
                            workspace_path: root.join("missing.rs").to_string_lossy().into_owned(),
                            depot_path: "//depot/missing.rs".to_owned(),
                            action: "edit".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                            moved_from: None,
                        },
                        OpenedFile {
                            workspace_path: inside.to_string_lossy().into_owned(),
                            depot_path: "//depot/src/main.rs".to_owned(),
                            action: "delete".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                            moved_from: None,
                        },
                        OpenedFile {
                            workspace_path: root
                                .parent()
                                .required("root parent")
                                .join("outside.rs")
                                .to_string_lossy()
                                .into_owned(),
                            depot_path: "//depot/outside.rs".to_owned(),
                            action: "edit".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                            moved_from: None,
                        },
                    ],
                    created_at: "2026-09-09T00:00:00Z".to_owned(),
                    updated_at: "2026-09-09T00:00:00Z".to_owned(),
                    blocks: None,
                },
            )]),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        };
        fs::write(
            root.parent().required("root parent").join("outside.rs"),
            b"outside",
        )
        .required("write outside");

        let entries =
            collect_pending_worktree_entries(&root, &pending).required("collect pending entries");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "worktree/src/main.rs");
    }

    #[test]
    fn capture_writes_exact_bytes_and_manifest() {
        let root = test_root("capture");
        let workspace = root.join("workspace");
        let repo = root.join("repo");
        let snapshot = root.join("snapshot");
        fs::create_dir_all(&workspace).required("create workspace");
        fs::create_dir_all(repo.join("src")).required("create repo");
        fs::write(workspace.join("streams.json"), br#"{"current":{}}"#).required("write streams");
        fs::write(repo.join("src").join("main.rs"), b"fn main() {}").required("write source");
        let pending = PendingState {
            version: 2,
            changelists: IndexMap::from([(
                "default".to_owned(),
                PendingChangelist {
                    description: "test".to_owned(),
                    files: vec![OpenedFile {
                        workspace_path: repo
                            .join("src")
                            .join("main.rs")
                            .to_string_lossy()
                            .into_owned(),
                        depot_path: "//depot/src/main.rs".to_owned(),
                        action: "edit".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: "1".to_owned(),
                        opened_at: "2026-09-09T00:00:00Z".to_owned(),
                        auto: None,
                        moved_from: None,
                    }],
                    created_at: "2026-09-09T00:00:00Z".to_owned(),
                    updated_at: "2026-09-09T00:00:00Z".to_owned(),
                    blocks: None,
                },
            )]),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        };
        let input = SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &repo,
            worktree: "default",
            head: Some("abc"),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-09T00:00:00Z",
            pending: &pending,
            sidequests_json: br#"{"version":1,"sidequests":{}}"#,
            state_info: Some("state"),
        };

        let manifest = capture_snapshot(&snapshot, &input).required("capture snapshot");

        assert_eq!(
            read_payload(&snapshot, "workspace/streams.json"),
            br#"{"current":{}}"#
        );
        assert_eq!(
            read_payload(&snapshot, "worktree/src/main.rs"),
            b"fn main() {}"
        );
        assert_eq!(
            read_payload(&snapshot, "sidequests.json"),
            br#"{"version":1,"sidequests":{}}"#
        );
        assert_eq!(manifest.kind, "soda-undo-snapshot");
        assert_eq!(manifest.workspace_files.len(), 1);
        assert_eq!(manifest.worktree_files.len(), 1);
        assert!(manifest.deleted_worktree_files.is_empty());
        assert_eq!(manifest.sidequests.len(), 1);
        assert!(!manifest.state_hash.is_empty());
        assert_eq!(
            read_snapshot_manifest(&snapshot).required("read snapshot manifest"),
            manifest
        );
        let without_profile = root.join("without-profile");
        let no_profile_manifest = capture_snapshot(
            &without_profile,
            &SnapshotCaptureInput {
                sidequests_json: b"",
                ..input
            },
        )
        .required("capture without a profile");
        assert!(no_profile_manifest.sidequests.is_empty());
        assert_eq!(no_profile_manifest.workspace_files.len(), 1);
        assert_eq!(no_profile_manifest.worktree_files.len(), 1);
        assert_eq!(
            read_snapshot_manifest(&without_profile).required("read no-profile snapshot"),
            no_profile_manifest
        );
    }

    #[test]
    fn default_state_hash_includes_head_ref_and_normalized_streams() {
        let root = test_root("default-state-hash");
        let workspace = root.join("workspace");
        let repo = root.join("repo");
        let first_snapshot = root.join("first");
        let second_snapshot = root.join("second");
        let third_snapshot = root.join("third");
        fs::create_dir_all(&workspace).required("create workspace");
        fs::create_dir_all(&repo).required("create repo");
        fs::write(
            workspace.join("streams.json"),
            br#"{"z":1,"a":{"b":2,"createdAt":"earlier"},"updatedAt":"earlier"}"#,
        )
        .required("write streams");
        let pending = PendingState {
            version: 2,
            changelists: IndexMap::new(),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        };
        let sidequests = br#"{"version":1,"sidequests":{}}"#;
        let first_input = SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &repo,
            worktree: "default",
            head: Some("head-one"),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-20T00:00:00Z",
            pending: &pending,
            sidequests_json: sidequests,
            state_info: None,
        };
        let second_input = SnapshotCaptureInput {
            head: Some("head-two"),
            ..first_input
        };

        let first = capture_snapshot(&first_snapshot, &first_input).required("capture first");
        let second = capture_snapshot(&second_snapshot, &second_input).required("capture second");
        fs::write(
            workspace.join("streams.json"),
            br#"{"a":{"createdAt":"later","b":2},"updatedAt":"later","z":1}"#,
        )
        .required("rewrite streams");
        let third_input = SnapshotCaptureInput {
            head: Some("head-one"),
            ..second_input
        };
        let third = capture_snapshot(&third_snapshot, &third_input).required("capture third");

        assert_ne!(first.state_hash, second.state_hash);
        assert_eq!(first.state_hash, third.state_hash);
    }

    #[test]
    fn snapshot_drift_capture_records_native_modified_new_and_deleted_entries() {
        let root = test_root("snapshot-drift-capture");
        let workspace = root.join("workspace");
        let repo = root.join("repo");
        let snapshot = root.join("snapshot");
        fs::create_dir_all(&workspace).required("create workspace");
        fs::create_dir_all(&repo).required("create repo");

        let repository = Repository::init(&repo).required("initialize repository");
        repository
            .set_head("refs/heads/main")
            .required("set repository branch");
        fs::write(repo.join("modified.rs"), b"before").required("write modified baseline");
        fs::write(repo.join("deleted.rs"), b"deleted baseline").required("write deleted baseline");
        let mut index = repository.index().required("read repository index");
        index
            .add_path(Path::new("modified.rs"))
            .required("stage modified baseline");
        index
            .add_path(Path::new("deleted.rs"))
            .required("stage deleted baseline");
        let tree_id = index.write_tree().required("write repository tree");
        index.write().required("write repository index");
        let tree = repository
            .find_tree(tree_id)
            .required("find repository tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("create signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
            .required("commit repository baseline");
        drop(tree);
        drop(repository);

        fs::write(repo.join("modified.rs"), b"after").required("write modified drift");
        fs::remove_file(repo.join("deleted.rs")).required("remove deleted drift");
        fs::write(repo.join("new.rs"), b"new").required("write new drift");

        let pending = PendingState {
            version: 2,
            changelists: IndexMap::new(),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        };
        let manifest = capture_snapshot(
            &snapshot,
            &SnapshotCaptureInput {
                workspace_root: &workspace,
                repo_root: &repo,
                worktree: "default",
                head: None,
                ref_name: None,
                created_at: "2026-09-09T00:00:00Z",
                pending: &pending,
                sidequests_json: br#"{"version":1,"sidequests":{}}"#,
                state_info: None,
            },
        )
        .required("capture drift snapshot");

        assert_eq!(read_payload(&snapshot, "worktree/modified.rs"), b"after");
        assert_eq!(read_payload(&snapshot, "worktree/new.rs"), b"new");
        assert_eq!(
            manifest.deleted_worktree_files,
            vec!["deleted.rs".to_owned()]
        );
        assert!(!manifest.state_hash.is_empty());
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn sidequest_snapshot_capture_scopes_global_registry() {
        let root = test_root("sidequest-snapshot-capture");
        let workspace = root.join("workspace");
        let repo = root.join("repo");
        let other_repo = root.join("other-repo");
        let profile = root.join("profile");
        let snapshot = root.join("snapshot");
        fs::create_dir_all(&workspace).required("create workspace");
        fs::create_dir_all(&repo).required("create repo");
        fs::create_dir_all(&other_repo).required("create other repo");
        fs::create_dir_all(&profile).required("create profile");
        let registry = serde_json::json!({
            "version": 2,
            "sidequests": {
                "current": {
                    "repoRoot": repo.to_string_lossy(),
                    "path": "current"
                },
                "other": {
                    "repoRoot": other_repo.to_string_lossy(),
                    "path": "other"
                }
            }
        });
        fs::write(
            profile.join("sidequests.json"),
            serde_json::to_vec(&registry).required("serialize registry"),
        )
        .required("write registry");
        let sidequests = read_scoped_sidequests(profile.join("sidequests.json"), &repo)
            .required("read scoped sidequests");
        let pending = PendingState {
            version: 2,
            changelists: IndexMap::new(),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        };

        let manifest = capture_snapshot(
            &snapshot,
            &SnapshotCaptureInput {
                workspace_root: &workspace,
                repo_root: &repo,
                worktree: "default",
                head: None,
                ref_name: None,
                created_at: "2026-09-20T00:00:00Z",
                pending: &pending,
                sidequests_json: &sidequests,
                state_info: None,
            },
        )
        .required("capture sidequest snapshot");
        let captured: serde_json::Value =
            serde_json::from_slice(&read_payload(&snapshot, "sidequests.json"))
                .required("parse captured sidequests");

        assert_eq!(captured["version"], 2);
        assert!(captured["sidequests"]["current"].is_object());
        assert!(captured["sidequests"]["other"].is_null());
        assert_eq!(manifest.sidequests.len(), 1);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn read_scoped_sidequests_acquires_canonical_global_registry_lock() {
        let root = test_root("sidequests-read-lock");
        let profile = root.join("profile");
        let repo = root.join("repo");
        fs::create_dir_all(&profile).required("create profile");
        fs::create_dir_all(&repo).required("create repo");
        let fast = crate::locks::LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);
        let mut held = crate::locks::acquire_resource(
            &crate::locks::LockResource::global_sidequest_registry(&profile),
            fast.clone(),
        )
        .required("hold registry lock");
        let error = super::read_scoped_sidequests_with_options(
            &profile.join("sidequests.json"),
            &repo,
            fast,
        )
        .err()
        .required("expected registry read lock contention");
        assert!(matches!(
            error,
            super::SnapshotCaptureError::Sidequests { .. }
        ));
        held.release().required("release registry lock");
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn collect_workspace_entries_excludes_resolution_cache_perf_and_scratch_index() {
        let root = test_root("exclude-derived-workspace-files");
        let workspace = root.join(".sd");
        let worktree_dir = workspace.join("worktrees").join("main");
        let perf_dir = workspace.join("perf");
        fs::create_dir_all(&worktree_dir).required("create worktree dir");
        fs::create_dir_all(&perf_dir).required("create perf dir");
        fs::write(workspace.join("streams.json"), b"{}\n").required("write streams.json");
        fs::write(
            workspace.join("resolution-cache.json"),
            b"{\"version\":2,\"entries\":{}}\n",
        )
        .required("write resolution-cache.json");
        fs::write(perf_dir.join("2026-12-11-doctor.json"), b"{}\n").required("write perf report");
        fs::write(
            worktree_dir.join("pending.json"),
            b"{\"version\":2,\"changelists\":{}}\n",
        )
        .required("write pending.json");
        fs::write(worktree_dir.join("scratch.idx"), b"DIRC").required("write scratch.idx");

        let entries = collect_workspace_entries(&workspace).required("collect workspace entries");
        let names = entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>();
        assert!(
            names.contains(&"workspace/streams.json"),
            "expected workspace/streams.json in {names:?}"
        );
        assert!(
            names.contains(&"workspace/worktrees/main/pending.json"),
            "expected pending.json in {names:?}"
        );
        assert!(
            !names
                .iter()
                .any(|name| name.ends_with("resolution-cache.json")),
            "resolution-cache.json must be excluded from undo snapshots: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.contains("/perf/")),
            "perf reports must be excluded from undo snapshots: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.ends_with("scratch.idx")),
            "scratch.idx must be excluded from undo snapshots: {names:?}"
        );
        fs::remove_dir_all(root).required("cleanup");
    }
}
