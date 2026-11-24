use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, SystemTimeError, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::git_engine::GitRepository;
use crate::sidecar;
use crate::workspace_paths::WorkspacePaths;

pub const REVIEW_SESSION_SCHEMA_VERSION: u64 = 1;

thread_local! {
    static STRUCTURE_PUBLICATIONS: std::cell::RefCell<Option<Vec<Value>>> =
        const { std::cell::RefCell::new(None) };
}

fn record_structure_publication(
    kind: &'static str,
    source_identity: Option<&Value>,
    binding_revision: Option<u64>,
    inventory_revision: Option<u64>,
) {
    STRUCTURE_PUBLICATIONS.with(|trace| {
        let mut binding = trace.borrow_mut();
        let Some(entries) = binding.as_mut() else {
            return;
        };
        let mut entry = Map::new();
        entry.insert("kind".to_owned(), Value::String(kind.to_owned()));
        entry.insert(
            "sourceIdentity".to_owned(),
            source_identity.cloned().unwrap_or(Value::Null),
        );
        entry.insert(
            "bindingRevision".to_owned(),
            binding_revision.map_or(Value::Null, Value::from),
        );
        entry.insert(
            "inventoryRevision".to_owned(),
            inventory_revision.map_or(Value::Null, Value::from),
        );
        entries.push(Value::Object(entry));
    });
}

pub fn begin_structure_publication_trace() {
    STRUCTURE_PUBLICATIONS.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
}

pub fn take_structure_publications() -> Vec<Value> {
    STRUCTURE_PUBLICATIONS.with(|trace| match trace.borrow_mut().as_mut() {
        Some(entries) => std::mem::take(entries),
        None => Vec::new(),
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReviewSessionSurface {
    #[serde(rename = "vdiff")]
    Vdiff,
    #[serde(rename = "tdiff")]
    Tdiff,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReviewSessionStatus {
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "suspended")]
    Suspended,
    #[serde(rename = "closed")]
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReviewRuntimeKind {
    #[serde(rename = "vdiff-worker")]
    VdiffWorker,
    #[serde(rename = "tdiff-process")]
    TdiffProcess,
    #[serde(rename = "native-viewer")]
    NativeViewer,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSessionManifest {
    pub schema_version: u64,
    pub session_id: String,
    pub surface: ReviewSessionSurface,
    pub status: ReviewSessionStatus,
    pub created_at: String,
    pub updated_at: String,
    pub repo_root: String,
    pub cwd: String,
    pub open_task_count: u64,
    pub rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSessionRuntime {
    pub schema_version: u64,
    pub kind: ReviewRuntimeKind,
    pub pid: u32,
    pub started_at: String,
    pub heartbeat_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSessionSnapshot {
    pub dir: PathBuf,
    pub manifest: ReviewSessionManifest,
    pub runtime: Option<ReviewSessionRuntime>,
    pub alive: bool,
    pub session_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStructureFile {
    pub id: String,
    pub path: String,
    pub cl: String,
    pub action: String,
    pub additions: Option<f64>,
    pub deletions: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSessionStructure {
    pub schema_version: u64,
    pub session_id: String,
    pub generated_at: String,
    pub files: Vec<ReviewStructureFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_identity: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory_revision: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeOwnership {
    Absent,
    Complete,
    Invalid(String),
}

pub fn classify_native_ownership(
    runtime_kind: Option<&ReviewRuntimeKind>,
    structure: Option<&ReviewSessionStructure>,
) -> NativeOwnership {
    let native_runtime = matches!(runtime_kind, Some(ReviewRuntimeKind::NativeViewer));
    let identity = structure.and_then(|structure| structure.source_identity.as_ref());
    let binding = structure.and_then(|structure| structure.binding_revision);
    let inventory = structure.and_then(|structure| structure.inventory_revision);
    let any_native =
        native_runtime || identity.is_some() || binding.is_some() || inventory.is_some();
    if !any_native {
        return NativeOwnership::Absent;
    }
    match complete_native_ownership(identity, binding, inventory) {
        Ok(()) => NativeOwnership::Complete,
        Err(reason) => NativeOwnership::Invalid(reason),
    }
}

fn complete_native_ownership(
    identity: Option<&Value>,
    binding: Option<u64>,
    inventory: Option<u64>,
) -> std::result::Result<(), String> {
    let Some(identity) = identity else {
        return Err("soda: native vdiff ownership is not ready.".to_owned());
    };
    let Some(object) = identity.as_object() else {
        return Err("soda: native vdiff sourceIdentity is malformed.".to_owned());
    };
    match object.get("kind").and_then(Value::as_str) {
        Some("workingSet") => {}
        Some("history") => {
            if object
                .get("oid")
                .and_then(Value::as_str)
                .is_none_or(|oid| oid.is_empty())
            {
                return Err("soda: native vdiff history identity is missing oid.".to_owned());
            }
        }
        _ => return Err("soda: native vdiff sourceIdentity kind is invalid.".to_owned()),
    }
    if binding.is_none() {
        return Err("soda: native vdiff ownership is missing bindingRevision.".to_owned());
    }
    if inventory.is_none() {
        return Err("soda: native vdiff ownership is missing inventoryRevision.".to_owned());
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateReviewSessionInput {
    pub workspace_dir: PathBuf,
    pub repo_root: PathBuf,
    pub session_id: String,
    pub surface: ReviewSessionSurface,
    pub cwd: PathBuf,
    pub open_task_count: u64,
    pub title: Option<String>,
    pub now: Option<String>,
}

impl CreateReviewSessionInput {
    pub fn new(
        workspace_dir: impl Into<PathBuf>,
        repo_root: impl Into<PathBuf>,
        session_id: impl Into<String>,
        surface: ReviewSessionSurface,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            workspace_dir: workspace_dir.into(),
            repo_root: repo_root.into(),
            session_id: session_id.into(),
            surface,
            cwd: cwd.into(),
            open_task_count: 0,
            title: None,
            now: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateReviewSessionRuntimeInput {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub runtime: ReviewSessionRuntimeInput,
    pub now: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSessionRuntimeInput {
    pub kind: ReviewRuntimeKind,
    pub pid: u32,
    pub started_at: String,
    pub heartbeat_at: String,
    pub url: Option<String>,
    pub capabilities: Vec<String>,
}

impl ReviewSessionRuntimeInput {
    pub fn new(
        kind: ReviewRuntimeKind,
        pid: u32,
        started_at: impl Into<String>,
        heartbeat_at: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            pid,
            started_at: started_at.into(),
            heartbeat_at: heartbeat_at.into(),
            url: None,
            capabilities: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateReviewSessionResult {
    pub session_id: String,
    pub dir: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DisposeReviewSessionOutcome {
    Deleted { session_id: String },
    Missing { session_id: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewSessionReclaimAction {
    KeepLive,
    DisposeDead,
    RemoveMalformed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSessionReclaimItem {
    pub session_id: String,
    pub path: PathBuf,
    pub action: ReviewSessionReclaimAction,
    pub detail: String,
    pub open_task_count: Option<u64>,
    pub alive: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSessionReclaimScan {
    pub items: Vec<ReviewSessionReclaimItem>,
    pub live_count: usize,
    pub dead_count: usize,
    pub malformed_count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSessionReclaimResult {
    pub scan: ReviewSessionReclaimScan,
    pub removed: Vec<String>,
    pub failed: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundReviewSession {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub session_dir: PathBuf,
}

#[derive(Debug)]
pub enum ReviewSessionError {
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    WriterBusy {
        path: PathBuf,
        detail: Option<String>,
    },
    WriterIo {
        path: PathBuf,
        source: io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    Clock {
        source: SystemTimeError,
    },
    InvalidSessionId(String),
    InvalidData {
        path: PathBuf,
        reason: String,
    },
}

impl fmt::Display for ReviewSessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io {
                operation,
                path,
                source,
            } => write!(
                formatter,
                "could not {operation} {}: {source}",
                path.display()
            ),
            Self::WriterBusy { path, detail } => match detail {
                Some(detail) => write!(
                    formatter,
                    "review writer is busy at {} ({detail})",
                    path.display()
                ),
                None => write!(formatter, "review writer is busy at {}", path.display()),
            },
            Self::WriterIo { path, source } => {
                write!(
                    formatter,
                    "could not lock review writer at {}: {source}",
                    path.display()
                )
            }
            Self::Json { path, source } => {
                write!(formatter, "could not parse {}: {source}", path.display())
            }
            Self::Clock { source } => write!(
                formatter,
                "could not create review session timestamp: {source}"
            ),
            Self::InvalidSessionId(session_id) => {
                write!(formatter, "invalid review session id: {session_id}")
            }
            Self::InvalidData { path, reason } => {
                write!(
                    formatter,
                    "invalid review session data at {}: {reason}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ReviewSessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::WriterIo { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            Self::Clock { source } => Some(source),
            Self::InvalidSessionId(_) | Self::InvalidData { .. } | Self::WriterBusy { .. } => None,
        }
    }
}

type Result<T> = std::result::Result<T, ReviewSessionError>;

#[derive(Debug)]
pub struct ReviewWriterGuard {
    _guard: crate::locks::LockGuard,
}

impl ReviewWriterGuard {
    fn new(guard: crate::locks::LockGuard) -> Self {
        Self { _guard: guard }
    }
}

fn canonical_repo_identity(repo_root: &Path) -> String {
    fs::canonicalize(repo_root)
        .unwrap_or_else(|_| repo_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn canonical_session_lock_id(session_id: &str) -> String {
    #[cfg(windows)]
    {
        session_id
            .to_ascii_lowercase()
            .trim_end_matches(['.', ' '])
            .to_owned()
    }
    #[cfg(not(windows))]
    {
        session_id.to_owned()
    }
}

pub fn acquire_review_writer_guard(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
) -> Result<ReviewWriterGuard> {
    let session_id = checked_session_id(session_id)?;
    let workspace_dir = workspace_dir.as_ref();
    let repository = GitRepository::discover(workspace_dir).map_err(|error| {
        ReviewSessionError::InvalidData {
            path: workspace_dir.to_path_buf(),
            reason: format!("could not discover review writer repository: {error}"),
        }
    })?;
    let common_git_dir = repository.info().common_git_dir.clone();
    let worktree = repository
        .info()
        .worktree
        .clone()
        .unwrap_or_else(|| workspace_dir.to_path_buf());
    let owner = common_git_dir.parent().unwrap_or(worktree.as_path());
    let identity = canonical_repo_identity(owner);
    let lock_session_id = canonical_session_lock_id(&session_id);
    let resource =
        crate::locks::LockResource::review_session(&common_git_dir, &identity, &lock_session_id);
    let path = resource.lock_file().to_path_buf();
    let options = crate::locks::LockOptions::default().with_max_retries(0);
    match crate::locks::acquire_resource(&resource, options) {
        Ok(guard) => Ok(ReviewWriterGuard::new(guard)),
        Err(error @ crate::locks::LockError::Contended { .. }) => {
            Err(ReviewSessionError::WriterBusy {
                path,
                detail: Some(error.to_string()),
            })
        }
        Err(crate::locks::LockError::Io { source, .. }) => {
            Err(ReviewSessionError::WriterIo { path, source })
        }
        Err(error) => Err(ReviewSessionError::InvalidData {
            path,
            reason: error.to_string(),
        }),
    }
}

pub fn review_sessions_root(workspace_dir: impl AsRef<Path>) -> PathBuf {
    workspace_dir.as_ref().join("review").join("sessions")
}

pub fn sanitize_session_id(session_id: &str) -> String {
    let mut sanitized = String::new();
    let mut last_was_disallowed = false;
    for character in session_id.trim().chars() {
        if character.is_ascii_alphanumeric()
            || character == '.'
            || character == '_'
            || character == '-'
        {
            sanitized.push(character);
            last_was_disallowed = false;
        } else if !last_was_disallowed {
            sanitized.push('-');
            last_was_disallowed = true;
        }
    }
    if sanitized == "." || sanitized == ".." {
        "-".to_owned()
    } else {
        sanitized
    }
}

pub fn review_session_dir(workspace_dir: impl AsRef<Path>, session_id: &str) -> PathBuf {
    review_sessions_root(workspace_dir).join(sanitize_session_id(session_id))
}

pub fn repo_workspace_dir(repo_root: impl AsRef<Path>) -> Result<PathBuf> {
    let repo_root = repo_root.as_ref();
    let repository =
        GitRepository::discover(repo_root).map_err(|error| ReviewSessionError::InvalidData {
            path: repo_root.to_path_buf(),
            reason: format!("could not discover repository: {error}"),
        })?;
    WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir)
        .map(|paths| paths.root().to_path_buf())
        .ok_or_else(|| ReviewSessionError::InvalidData {
            path: repo_root.to_path_buf(),
            reason: "repository common git directory has no parent".to_owned(),
        })
}

pub fn is_workspace_initialized(repo_root: impl AsRef<Path>) -> Result<bool> {
    let workspace_dir = repo_workspace_dir(repo_root)?;
    is_workspace_initialized_at(&workspace_dir)
}

fn is_workspace_initialized_at(workspace_dir: &Path) -> Result<bool> {
    if !exists(&workspace_dir.join("meta.json"))? {
        return Ok(false);
    }
    match fs::read_to_string(workspace_dir.join("repo-id")) {
        Ok(repo_id) => Ok(!repo_id.trim().is_empty()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(ReviewSessionError::Io {
            operation: "read repository identity",
            path: workspace_dir.join("repo-id"),
            source,
        }),
    }
}

pub fn create_review_session(input: CreateReviewSessionInput) -> Result<CreateReviewSessionResult> {
    let session_id = checked_session_id(&input.session_id)?;
    let _writer = acquire_review_writer_guard(&input.repo_root, &session_id)?;
    create_review_session_inner(input, session_id)
}

fn create_review_session_inner(
    input: CreateReviewSessionInput,
    session_id: String,
) -> Result<CreateReviewSessionResult> {
    let dir = checked_session_dir(&input.workspace_dir, &session_id)?;
    fs::create_dir_all(dir.join("runtime")).map_err(|source| ReviewSessionError::Io {
        operation: "create review session runtime directory",
        path: dir.join("runtime"),
        source,
    })?;
    fs::create_dir_all(dir.join("logs")).map_err(|source| ReviewSessionError::Io {
        operation: "create review session log directory",
        path: dir.join("logs"),
        source,
    })?;

    let now = match input.now {
        Some(now) => now,
        None => current_timestamp()?,
    };
    let manifest = ReviewSessionManifest {
        schema_version: REVIEW_SESSION_SCHEMA_VERSION,
        session_id: session_id.clone(),
        surface: input.surface,
        status: ReviewSessionStatus::Running,
        created_at: now.clone(),
        updated_at: now,
        repo_root: input.repo_root.to_string_lossy().into_owned(),
        cwd: input.cwd.to_string_lossy().into_owned(),
        open_task_count: input.open_task_count,
        rev: 0,
        title: input.title,
    };
    write_json(&manifest_path(&dir), &manifest)?;
    let journal = dir.join("journal.ndjson");
    if !journal.exists() {
        write_bytes(&journal, b"")?;
    }
    Ok(CreateReviewSessionResult { session_id, dir })
}

pub fn update_review_session_runtime(input: UpdateReviewSessionRuntimeInput) -> Result<()> {
    let session_id = checked_session_id(&input.session_id)?;
    let _writer = acquire_review_writer_guard(&input.workspace_dir, &session_id)?;
    update_review_session_runtime_inner(input, &session_id)
}

fn update_review_session_runtime_inner(
    input: UpdateReviewSessionRuntimeInput,
    session_id: &str,
) -> Result<()> {
    let dir = require_session_dir(&input.workspace_dir, session_id)?;
    let mut manifest = read_manifest(&manifest_path(&dir))?;
    let runtime = ReviewSessionRuntime {
        schema_version: REVIEW_SESSION_SCHEMA_VERSION,
        kind: input.runtime.kind,
        pid: input.runtime.pid,
        started_at: input.runtime.started_at,
        heartbeat_at: input.runtime.heartbeat_at,
        url: input.runtime.url,
        capabilities: if input.runtime.capabilities.is_empty() {
            None
        } else {
            Some(input.runtime.capabilities)
        },
    };
    write_json(&runtime_path(&dir), &runtime)?;
    manifest.status = ReviewSessionStatus::Running;
    manifest.updated_at = match input.now {
        Some(now) => now,
        None => current_timestamp()?,
    };
    manifest.rev = manifest.rev.saturating_add(1);
    write_json(&manifest_path(&dir), &manifest)
}

pub fn clear_review_session_runtime(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
) -> Result<()> {
    let session_id = checked_session_id(session_id)?;
    let workspace_dir = workspace_dir.as_ref();
    let _writer = acquire_review_writer_guard(workspace_dir, &session_id)?;
    let dir = checked_session_dir(workspace_dir, &session_id)?;
    let path = runtime_path(&dir);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ReviewSessionError::Io {
            operation: "remove review session runtime",
            path,
            source,
        }),
    }
}

pub fn write_review_session_structure(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
    structure: &ReviewSessionStructure,
) -> Result<()> {
    let session_id = checked_session_id(session_id)?;
    let workspace_dir = workspace_dir.as_ref();
    let _writer = acquire_review_writer_guard(workspace_dir, &session_id)?;
    write_review_session_structure_inner(workspace_dir, &session_id, structure)
}

fn write_review_session_structure_inner(
    workspace_dir: &Path,
    session_id: &str,
    structure: &ReviewSessionStructure,
) -> Result<()> {
    let dir = require_session_dir(workspace_dir, session_id)?;
    let path = structure_path(&dir);
    validate_structure(structure, &path)?;
    sidecar::write_json_atomic(&path, structure).map_err(|error| {
        ReviewSessionError::InvalidData {
            path,
            reason: error.to_string(),
        }
    })?;
    record_structure_publication(
        "structure",
        structure.source_identity.as_ref(),
        structure.binding_revision,
        structure.inventory_revision,
    );
    Ok(())
}

pub fn commit_bound_review_structure(
    bound: &BoundReviewSession,
    records: &[Value],
    generated_at: String,
) -> Result<ReviewSessionStructure> {
    let _writer = acquire_review_writer_guard(&bound.workspace_dir, &bound.session_id)?;
    let structure =
        build_review_session_structure(bound.session_id.clone(), records, Some(generated_at))?;
    let session_dir = require_session_dir(&bound.workspace_dir, &bound.session_id)?;
    let path = structure_path(&session_dir);
    validate_structure(&structure, &path)?;
    sidecar::write_json_atomic(&path, &structure).map_err(|error| {
        ReviewSessionError::InvalidData {
            path,
            reason: error.to_string(),
        }
    })?;
    record_structure_publication(
        "commit_bound",
        structure.source_identity.as_ref(),
        structure.binding_revision,
        structure.inventory_revision,
    );
    Ok(structure)
}

pub fn read_review_session_structure(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
) -> Result<Option<ReviewSessionStructure>> {
    let session_id = checked_session_id(session_id)?;
    let dir = checked_session_dir(workspace_dir, &session_id)?;
    let path = structure_path(&dir);
    if !path.exists() {
        return Ok(None);
    }
    let structure = read_json::<ReviewSessionStructure>(&path)?;
    validate_structure(&structure, &path)?;
    Ok(Some(structure))
}

pub fn read_review_session(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
) -> Result<Option<ReviewSessionSnapshot>> {
    read_review_session_with_liveness(workspace_dir, session_id, default_is_process_alive)
}

pub fn read_review_session_with_liveness(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
    is_process_alive: impl Fn(u32) -> bool,
) -> Result<Option<ReviewSessionSnapshot>> {
    let session_id = checked_session_id(session_id)?;
    let dir = checked_session_dir(workspace_dir, &session_id)?;
    let path = manifest_path(&dir);
    if !path.exists() {
        return Ok(None);
    }
    let manifest = read_manifest(&path)?;
    if manifest.session_id != session_id {
        return Err(ReviewSessionError::InvalidData {
            path,
            reason: format!(
                "manifest sessionId {} does not match directory {}",
                manifest.session_id, session_id
            ),
        });
    }
    let runtime = read_optional_json::<ReviewSessionRuntime>(&runtime_path(&dir))?;
    if let Some(runtime) = &runtime {
        validate_runtime(runtime, &runtime_path(&dir))?;
    }
    let alive = runtime
        .as_ref()
        .is_some_and(|runtime| is_process_alive(runtime.pid));
    Ok(Some(ReviewSessionSnapshot {
        dir,
        manifest,
        runtime,
        alive,
        session_id,
    }))
}

pub fn list_review_sessions(workspace_dir: impl AsRef<Path>) -> Result<Vec<ReviewSessionSnapshot>> {
    list_review_sessions_with_liveness(workspace_dir, default_is_process_alive)
}

pub fn list_review_sessions_with_liveness(
    workspace_dir: impl AsRef<Path>,
    is_process_alive: impl Fn(u32) -> bool + Copy,
) -> Result<Vec<ReviewSessionSnapshot>> {
    let workspace_dir = workspace_dir.as_ref().to_path_buf();
    let root = review_sessions_root(&workspace_dir);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(&root).map_err(|source| ReviewSessionError::Io {
        operation: "read review sessions",
        path: root.clone(),
        source,
    })?;
    let mut sessions = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ReviewSessionError::Io {
            operation: "read review session entry",
            path: root.clone(),
            source,
        })?;
        if !entry
            .file_type()
            .map_err(|source| ReviewSessionError::Io {
                operation: "read review session entry type",
                path: entry.path(),
                source,
            })?
            .is_dir()
        {
            continue;
        }
        let entry_id = entry.file_name().to_string_lossy().into_owned();
        if let Ok(Some(snapshot)) =
            read_review_session_with_liveness(&workspace_dir, &entry_id, is_process_alive)
        {
            sessions.push(snapshot);
        }
    }
    sessions.sort_by(|left, right| left.session_id.cmp(&right.session_id));
    Ok(sessions)
}

pub fn dispose_review_session(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
) -> Result<DisposeReviewSessionOutcome> {
    let session_id = checked_session_id(session_id)?;
    let workspace_dir = workspace_dir.as_ref();
    let _writer = acquire_review_writer_guard(workspace_dir, &session_id)?;
    let dir = checked_session_dir(workspace_dir, &session_id)?;
    let manifest_file = manifest_path(&dir);
    if !manifest_file.exists() {
        return Ok(DisposeReviewSessionOutcome::Missing { session_id });
    }
    let manifest = read_manifest(&manifest_file)?;
    fs::remove_dir_all(&dir).map_err(|source| ReviewSessionError::Io {
        operation: "delete review session",
        path: dir,
        source,
    })?;
    Ok(DisposeReviewSessionOutcome::Deleted {
        session_id: manifest.session_id,
    })
}

pub fn scan_review_sessions_for_reclaim(
    workspace_dir: impl AsRef<Path>,
) -> Result<ReviewSessionReclaimScan> {
    scan_review_sessions_for_reclaim_with_liveness(workspace_dir, default_is_process_alive)
}

pub fn scan_review_sessions_for_reclaim_with_liveness(
    workspace_dir: impl AsRef<Path>,
    is_process_alive: impl Fn(u32) -> bool + Copy,
) -> Result<ReviewSessionReclaimScan> {
    let workspace_dir = workspace_dir.as_ref();
    let root = review_sessions_root(workspace_dir);
    if !root.exists() {
        return Ok(empty_reclaim_scan());
    }
    let entries = fs::read_dir(&root).map_err(|source| ReviewSessionError::Io {
        operation: "read review sessions for reclaim",
        path: root.clone(),
        source,
    })?;
    let mut items = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ReviewSessionError::Io {
            operation: "read review session reclaim entry",
            path: root.clone(),
            source,
        })?;
        let file_type = entry.file_type().map_err(|source| ReviewSessionError::Io {
            operation: "read review session reclaim entry type",
            path: entry.path(),
            source,
        })?;
        if !file_type.is_dir() {
            continue;
        }
        let entry_id = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        match read_review_session_with_liveness(workspace_dir, &entry_id, is_process_alive) {
            Ok(Some(snapshot)) if snapshot.alive => items.push(ReviewSessionReclaimItem {
                session_id: snapshot.session_id,
                path,
                action: ReviewSessionReclaimAction::KeepLive,
                detail: format!(
                    "runtime pid {} is alive",
                    snapshot.runtime.as_ref().map_or(0, |runtime| runtime.pid)
                ),
                open_task_count: Some(snapshot.manifest.open_task_count),
                alive: Some(true),
            }),
            Ok(Some(snapshot)) => items.push(ReviewSessionReclaimItem {
                session_id: snapshot.session_id,
                path,
                action: ReviewSessionReclaimAction::DisposeDead,
                detail: snapshot.runtime.as_ref().map_or_else(
                    || "no live runtime".to_owned(),
                    |runtime| format!("runtime pid {} is dead", runtime.pid),
                ),
                open_task_count: Some(snapshot.manifest.open_task_count),
                alive: Some(false),
            }),
            Ok(None)
            | Err(ReviewSessionError::Json { .. } | ReviewSessionError::InvalidData { .. }) => {
                items.push(ReviewSessionReclaimItem {
                    session_id: entry_id,
                    path,
                    action: ReviewSessionReclaimAction::RemoveMalformed,
                    detail: "session directory is missing a readable manifest".to_owned(),
                    open_task_count: None,
                    alive: None,
                })
            }
            Err(error) => return Err(error),
        }
    }
    items.sort_by(|left, right| left.session_id.cmp(&right.session_id));
    let mut scan = empty_reclaim_scan();
    scan.live_count = items
        .iter()
        .filter(|item| item.action == ReviewSessionReclaimAction::KeepLive)
        .count();
    scan.dead_count = items
        .iter()
        .filter(|item| item.action == ReviewSessionReclaimAction::DisposeDead)
        .count();
    scan.malformed_count = items
        .iter()
        .filter(|item| item.action == ReviewSessionReclaimAction::RemoveMalformed)
        .count();
    scan.items = items;
    Ok(scan)
}

pub fn reclaim_review_sessions(
    workspace_dir: impl AsRef<Path>,
    fix: bool,
) -> Result<ReviewSessionReclaimResult> {
    reclaim_review_sessions_with_liveness(workspace_dir, fix, default_is_process_alive)
}

pub fn reclaim_review_sessions_with_liveness(
    workspace_dir: impl AsRef<Path>,
    fix: bool,
    is_process_alive: impl Fn(u32) -> bool + Copy,
) -> Result<ReviewSessionReclaimResult> {
    let workspace_dir = workspace_dir.as_ref();
    let scan = scan_review_sessions_for_reclaim_with_liveness(workspace_dir, is_process_alive)?;
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    if !fix {
        return Ok(ReviewSessionReclaimResult {
            scan,
            removed,
            failed,
        });
    }
    for item in &scan.items {
        let _writer = match acquire_review_writer_guard(workspace_dir, &item.session_id) {
            Ok(writer) => writer,
            Err(ReviewSessionError::WriterBusy { .. }) => {
                failed.push(item.session_id.clone());
                continue;
            }
            Err(error) => return Err(error),
        };
        match read_review_session_with_liveness(workspace_dir, &item.session_id, is_process_alive) {
            Ok(Some(snapshot)) if snapshot.alive => continue,
            Ok(Some(snapshot)) => {
                fs::remove_dir_all(&snapshot.dir).map_err(|source| ReviewSessionError::Io {
                    operation: "remove dead review session",
                    path: snapshot.dir.clone(),
                    source,
                })?;
                removed.push(item.session_id.clone());
            }
            Ok(None)
            | Err(ReviewSessionError::Json { .. } | ReviewSessionError::InvalidData { .. }) => {
                if item.path.exists() {
                    fs::remove_dir_all(&item.path).map_err(|source| ReviewSessionError::Io {
                        operation: "remove malformed review session",
                        path: item.path.clone(),
                        source,
                    })?;
                }
                removed.push(item.session_id.clone());
            }
            Err(error) => return Err(error),
        }
    }
    Ok(ReviewSessionReclaimResult {
        scan,
        removed,
        failed,
    })
}

pub fn default_is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let mut system = System::new();
    let process_id = Pid::from_u32(pid);
    system.refresh_processes(ProcessesToUpdate::Some(&[process_id]), true);
    system.process(process_id).is_some()
}

pub fn build_review_session_structure(
    session_id: impl Into<String>,
    records: &[Value],
    generated_at: Option<String>,
) -> Result<ReviewSessionStructure> {
    let mut files = records
        .iter()
        .filter_map(review_structure_file)
        .collect::<Vec<_>>();
    files.sort_by(|left, right| {
        normalize_path(&left.path)
            .cmp(&normalize_path(&right.path))
            .then_with(|| left.cl.cmp(&right.cl))
    });
    Ok(ReviewSessionStructure {
        schema_version: REVIEW_SESSION_SCHEMA_VERSION,
        session_id: session_id.into(),
        generated_at: match generated_at {
            Some(generated_at) => generated_at,
            None => current_timestamp()?,
        },
        files,
        source_identity: None,
        binding_revision: None,
        inventory_revision: None,
    })
}

pub fn filter_review_structure_files<'a>(
    structure: &'a ReviewSessionStructure,
    file_filter: Option<&str>,
) -> Vec<&'a ReviewStructureFile> {
    let Some(file_filter) = file_filter.filter(|filter| !filter.is_empty()) else {
        return structure.files.iter().collect();
    };
    let needle = normalize_path(file_filter);
    structure
        .files
        .iter()
        .filter(|file| {
            let path = normalize_path(&file.path);
            path == needle || path.ends_with(&format!("/{needle}")) || file.id == file_filter
        })
        .collect()
}

pub fn try_bind_review_session(
    input: BindReviewSessionInput,
) -> Result<Option<BoundReviewSession>> {
    let repo_root = match resolve_repo_root(input.cwd.as_path(), input.repo_root_hint.as_deref())? {
        Some(repo_root) => repo_root,
        None => return Ok(None),
    };
    let repository =
        GitRepository::discover(&repo_root).map_err(|error| ReviewSessionError::InvalidData {
            path: repo_root.clone(),
            reason: format!("could not discover repository: {error}"),
        })?;
    let workspace_dir = WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir)
        .map(|paths| paths.root().to_path_buf())
        .ok_or_else(|| ReviewSessionError::InvalidData {
            path: repo_root.clone(),
            reason: "repository common git directory has no parent".to_owned(),
        })?;
    if !is_workspace_initialized_at(&workspace_dir)? {
        return Ok(None);
    }
    let session_id = checked_session_id(&input.session_id)?;
    let _writer = acquire_review_writer_guard(&repo_root, &session_id)?;
    create_review_session_inner(
        CreateReviewSessionInput {
            workspace_dir: workspace_dir.to_path_buf(),
            repo_root: repo_root.clone(),
            session_id: session_id.clone(),
            surface: input.surface,
            cwd: input.cwd,
            open_task_count: input.open_task_count,
            title: input.title,
            now: input.now.clone(),
        },
        session_id.clone(),
    )?;
    update_review_session_runtime_inner(
        UpdateReviewSessionRuntimeInput {
            workspace_dir: workspace_dir.to_path_buf(),
            session_id: session_id.clone(),
            runtime: input.runtime,
            now: input.now.clone(),
        },
        &session_id,
    )?;
    if let Some(records) = input.records {
        let structure = build_review_session_structure(
            session_id.clone(),
            &records,
            input.generated_at.or(input.now),
        )?;
        write_review_session_structure_inner(&workspace_dir, &session_id, &structure)?;
    }
    Ok(Some(BoundReviewSession {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id,
        session_dir: review_session_dir(workspace_dir, &input.session_id),
    }))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BindReviewSessionInput {
    pub session_id: String,
    pub surface: ReviewSessionSurface,
    pub cwd: PathBuf,
    pub repo_root_hint: Option<PathBuf>,
    pub runtime: ReviewSessionRuntimeInput,
    pub records: Option<Vec<Value>>,
    pub open_task_count: u64,
    pub title: Option<String>,
    pub now: Option<String>,
    pub generated_at: Option<String>,
}

pub fn try_refresh_review_session_structure(
    bound: &BoundReviewSession,
    records: &[Value],
    generated_at: Option<String>,
) -> Result<()> {
    let structure =
        build_review_session_structure(bound.session_id.clone(), records, generated_at)?;
    write_review_session_structure(&bound.workspace_dir, &bound.session_id, &structure)
}

pub fn try_dispose_bound_review_session(
    bound: Option<&BoundReviewSession>,
) -> Result<Option<DisposeReviewSessionOutcome>> {
    bound
        .map(|bound| dispose_review_session(&bound.workspace_dir, &bound.session_id))
        .transpose()
}

fn checked_session_id(session_id: &str) -> Result<String> {
    let sanitized = sanitize_session_id(session_id);
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        return Err(ReviewSessionError::InvalidSessionId(session_id.to_owned()));
    }
    Ok(sanitized)
}

fn checked_session_dir(workspace_dir: impl AsRef<Path>, session_id: &str) -> Result<PathBuf> {
    let session_id = checked_session_id(session_id)?;
    let root = review_sessions_root(workspace_dir);
    let dir = root.join(&session_id);
    if dir.parent() != Some(root.as_path()) {
        return Err(ReviewSessionError::InvalidSessionId(session_id));
    }
    Ok(dir)
}

fn require_session_dir(workspace_dir: impl AsRef<Path>, session_id: &str) -> Result<PathBuf> {
    let dir = checked_session_dir(workspace_dir, session_id)?;
    if !manifest_path(&dir).exists() {
        return Err(ReviewSessionError::InvalidData {
            path: dir,
            reason: "review session manifest is missing".to_owned(),
        });
    }
    Ok(dir)
}

fn manifest_path(session_dir: &Path) -> PathBuf {
    session_dir.join("manifest.json")
}

fn runtime_path(session_dir: &Path) -> PathBuf {
    session_dir.join("runtime").join("process.json")
}

fn structure_path(session_dir: &Path) -> PathBuf {
    session_dir.join("structure.json")
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|source| ReviewSessionError::Json {
        path: path.to_path_buf(),
        source,
    })?;
    write_bytes(path, &bytes)
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes).map_err(|source| ReviewSessionError::Io {
        operation: "write review session file",
        path: path.to_path_buf(),
        source,
    })
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let contents = fs::read_to_string(path).map_err(|source| ReviewSessionError::Io {
        operation: "read review session file",
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_str(&contents).map_err(|source| ReviewSessionError::Json {
        path: path.to_path_buf(),
        source,
    })
}

fn read_optional_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    if !path.exists() {
        return Ok(None);
    }
    read_json(path).map(Some)
}

fn read_manifest(path: &Path) -> Result<ReviewSessionManifest> {
    let manifest: ReviewSessionManifest = read_json(path)?;
    if manifest.schema_version != REVIEW_SESSION_SCHEMA_VERSION {
        return Err(ReviewSessionError::InvalidData {
            path: path.to_path_buf(),
            reason: format!(
                "unsupported schemaVersion {} (expected {})",
                manifest.schema_version, REVIEW_SESSION_SCHEMA_VERSION
            ),
        });
    }
    if manifest.session_id.is_empty() {
        return Err(ReviewSessionError::InvalidData {
            path: path.to_path_buf(),
            reason: "manifest sessionId is required".to_owned(),
        });
    }
    Ok(manifest)
}

fn validate_runtime(runtime: &ReviewSessionRuntime, path: &Path) -> Result<()> {
    if runtime.schema_version != REVIEW_SESSION_SCHEMA_VERSION {
        return Err(ReviewSessionError::InvalidData {
            path: path.to_path_buf(),
            reason: format!(
                "unsupported schemaVersion {} (expected {})",
                runtime.schema_version, REVIEW_SESSION_SCHEMA_VERSION
            ),
        });
    }
    if runtime.pid == 0 {
        return Err(ReviewSessionError::InvalidData {
            path: path.to_path_buf(),
            reason: "runtime pid must be positive".to_owned(),
        });
    }
    Ok(())
}

fn validate_structure(structure: &ReviewSessionStructure, path: &Path) -> Result<()> {
    if structure.schema_version != REVIEW_SESSION_SCHEMA_VERSION {
        return Err(ReviewSessionError::InvalidData {
            path: path.to_path_buf(),
            reason: format!(
                "unsupported schemaVersion {} (expected {})",
                structure.schema_version, REVIEW_SESSION_SCHEMA_VERSION
            ),
        });
    }
    if structure.session_id.is_empty() {
        return Err(ReviewSessionError::InvalidData {
            path: path.to_path_buf(),
            reason: "structure sessionId is required".to_owned(),
        });
    }
    Ok(())
}

fn exists(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(ReviewSessionError::Io {
            operation: "inspect review workspace",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn resolve_repo_root(cwd: &Path, hint: Option<&Path>) -> Result<Option<PathBuf>> {
    if let Some(root) = find_repo_root(cwd)? {
        return Ok(Some(root));
    }
    if let Some(hint) = hint {
        if let Some(root) = find_repo_root(hint)? {
            return Ok(Some(root));
        }
    }
    find_repo_root(cwd)
}

fn find_repo_root(start: &Path) -> Result<Option<PathBuf>> {
    let mut current = if start.is_file() {
        start.parent().unwrap_or(start).to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if exists(&current.join(".git"))? {
            return Ok(Some(current));
        }
        let Some(parent) = current.parent() else {
            return Ok(None);
        };
        if parent == current {
            return Ok(None);
        }
        current = parent.to_path_buf();
    }
}

fn review_structure_file(record: &Value) -> Option<ReviewStructureFile> {
    let record = record.as_object()?;
    if record.get("kind").and_then(Value::as_str) != Some("file") {
        return None;
    }
    let path = record
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let cl = record
        .get("cl")
        .and_then(Value::as_str)
        .filter(|cl| !cl.is_empty())
        .unwrap_or("default");
    Some(ReviewStructureFile {
        id: format!("{cl}\n{path}"),
        path: path.to_owned(),
        cl: cl.to_owned(),
        action: record
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        additions: review_count(record, "additions"),
        deletions: review_count(record, "deletions"),
    })
}

fn review_count(record: &Map<String, Value>, name: &str) -> Option<f64> {
    record.get(name).and_then(number_value).or_else(|| {
        record
            .get("stats")
            .and_then(Value::as_object)
            .and_then(|stats| stats.get(name))
            .and_then(number_value)
    })
}

pub(crate) fn number_value(value: &Value) -> Option<f64> {
    if let Some(number) = value.as_f64() {
        return number.is_finite().then_some(number);
    }
    let value = value.as_str()?.trim_matches(is_ecmascript_whitespace);
    if value.is_empty() {
        return None;
    }
    let parsed = if let Some(digits) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        parse_radix_number(digits, 16)
    } else if let Some(digits) = value
        .strip_prefix("0b")
        .or_else(|| value.strip_prefix("0B"))
    {
        parse_radix_number(digits, 2)
    } else if let Some(digits) = value
        .strip_prefix("0o")
        .or_else(|| value.strip_prefix("0O"))
    {
        parse_radix_number(digits, 8)
    } else {
        value.parse::<f64>().ok()
    }?;
    parsed.is_finite().then_some(parsed)
}

fn parse_radix_number(digits: &str, radix: u32) -> Option<f64> {
    if digits.is_empty() {
        return None;
    }
    let bits_per_digit = radix.trailing_zeros() as usize;
    let mut first = None;
    let mut significant_digits = 0usize;
    for digit in digits.chars() {
        let value = digit.to_digit(radix)?;
        if value != 0 || first.is_some() {
            first.get_or_insert(value);
            significant_digits += 1;
        }
    }
    let first = match first {
        Some(first) => first,
        None => return Some(0.0),
    };
    let leading_bits = (32 - first.leading_zeros()) as usize;
    let exponent = leading_bits
        .checked_add((significant_digits - 1).checked_mul(bits_per_digit)?)?
        .checked_sub(1)?;
    if exponent > 1023 {
        return Some(f64::INFINITY);
    }
    let mut significand = 0u64;
    let mut kept = 0;
    let mut guard = false;
    let mut sticky = false;
    let mut started = false;
    for digit in digits.chars() {
        let value = digit.to_digit(radix)?;
        if !started && value == 0 {
            continue;
        }
        started = true;
        let width = if significand == 0 && kept == 0 {
            (32 - value.leading_zeros()) as usize
        } else {
            bits_per_digit
        };
        for shift in (0..width).rev() {
            let bit = (value >> shift) & 1;
            if kept < 53 {
                significand = (significand << 1) | u64::from(bit);
                kept += 1;
            } else if kept == 53 {
                guard = bit != 0;
                kept += 1;
            } else {
                sticky |= bit != 0;
            }
        }
    }
    if kept < 53 {
        significand <<= 53 - kept;
    }
    if guard && (sticky || significand & 1 != 0) {
        significand += 1;
    }
    let mut exponent = exponent;
    if significand == 1 << 53 {
        significand >>= 1;
        exponent += 1;
    }
    if exponent > 1023 {
        return Some(f64::INFINITY);
    }
    Some(f64::from_bits(
        ((exponent as u64 + 1023) << 52) | (significand & ((1 << 52) - 1)),
    ))
}

pub(crate) fn is_ecmascript_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'
            | '\u{000a}'
            | '\u{000b}'
            | '\u{000c}'
            | '\u{000d}'
            | '\u{0020}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn empty_reclaim_scan() -> ReviewSessionReclaimScan {
    ReviewSessionReclaimScan {
        items: Vec::new(),
        live_count: 0,
        dead_count: 0,
        malformed_count: 0,
    }
}

pub(crate) fn current_timestamp() -> Result<String> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|source| ReviewSessionError::Clock { source })?;
    let total_seconds = duration.as_secs();
    let days =
        i64::try_from(total_seconds / 86_400).map_err(|_| ReviewSessionError::InvalidData {
            path: PathBuf::from("<system clock>"),
            reason: "review session timestamp is outside the calendar range".to_owned(),
        })?;
    let seconds = total_seconds % 86_400;
    let (year, month, day) =
        civil_from_days(days).ok_or_else(|| ReviewSessionError::InvalidData {
            path: PathBuf::from("<system clock>"),
            reason: "review session timestamp cannot be converted to a calendar date".to_owned(),
        })?;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60,
        duration.subsec_millis()
    ))
}

fn civil_from_days(days: i64) -> Option<(i64, i64, i64)> {
    let shifted = days.checked_add(719_468)?;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    Some((year, month, day))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn workspace(prefix: &str) -> TestResult<(PathBuf, PathBuf)> {
        let root = std::env::temp_dir().join(format!(
            "soda-review-{prefix}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join(".sd"))?;
        git2::Repository::init(&root)?;
        Ok((root.clone(), root.join(".sd")))
    }

    fn initialized_repo(prefix: &str) -> TestResult<(PathBuf, PathBuf)> {
        let (root, workspace_dir) = workspace(prefix)?;
        git2::Repository::init(&root)?;
        fs::write(workspace_dir.join("meta.json"), b"{\"version\":1}\n")?;
        fs::write(workspace_dir.join("repo-id"), b"test-repo\n")?;
        Ok((root, workspace_dir))
    }

    fn linked_initialized_repo(prefix: &str) -> TestResult<(PathBuf, PathBuf, PathBuf)> {
        let (root, workspace_dir) = workspace(prefix)?;
        let repository = git2::Repository::init(&root)?;
        fs::write(root.join("tracked.txt"), b"tracked\n")?;
        let mut index = repository.index()?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let tree = repository.find_tree(tree_id)?;
        let signature = git2::Signature::now("Soda Review Test", "review@example.invalid")?;
        repository.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])?;
        let linked_path = root.join("linked");
        repository.worktree("linked", &linked_path, None)?;
        fs::write(workspace_dir.join("meta.json"), b"{\"version\":1}\n")?;
        fs::write(workspace_dir.join("repo-id"), b"test-repo\n")?;
        Ok((root, workspace_dir, linked_path))
    }

    fn assert_iso8601_utc_millis(value: &str) {
        assert_eq!(value.len(), 24);
        for index in [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18, 20, 21, 22] {
            assert!(value.as_bytes()[index].is_ascii_digit());
        }
        for index in [4, 7] {
            assert_eq!(value.as_bytes()[index], b'-');
        }
        assert_eq!(value.as_bytes()[10], b'T');
        for index in [13, 16] {
            assert_eq!(value.as_bytes()[index], b':');
        }
        assert_eq!(value.as_bytes()[19], b'.');
        assert_eq!(value.as_bytes()[23], b'Z');
    }

    fn cleanup(root: &Path) {
        let _ = fs::remove_dir_all(root);
    }

    fn create(root: &Path, workspace_dir: &Path, id: &str) -> TestResult {
        create_review_session(CreateReviewSessionInput {
            workspace_dir: workspace_dir.to_path_buf(),
            repo_root: root.to_path_buf(),
            session_id: id.to_owned(),
            surface: ReviewSessionSurface::Vdiff,
            cwd: root.to_path_buf(),
            open_task_count: 0,
            title: None,
            now: Some("2026-08-14T01:00:00.000Z".to_owned()),
        })?;
        Ok(())
    }

    #[test]
    fn quality_review_writer_guard_excludes_concurrent_holder() -> TestResult {
        let (root, workspace_dir) = initialized_repo("writer-guard")?;
        let first = acquire_review_writer_guard(&workspace_dir, "sess-a")?;
        let second = match acquire_review_writer_guard(&workspace_dir, "sess-a") {
            Ok(_) => return Err(std::io::Error::other("second writer guard was not busy").into()),
            Err(error) => error,
        };
        assert!(matches!(second, ReviewSessionError::WriterBusy { .. }));
        drop(first);
        acquire_review_writer_guard(&workspace_dir, "sess-a")?;
        cleanup(&root);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn quality_review_writer_guard_canonicalizes_windows_session_aliases() -> TestResult {
        let (root, workspace_dir) = initialized_repo("writer-guard-alias")?;
        let first = acquire_review_writer_guard(&workspace_dir, "sess")?;
        let alias = match acquire_review_writer_guard(&workspace_dir, "sess.") {
            Ok(_) => return Err(std::io::Error::other("Windows alias was not busy").into()),
            Err(error) => error,
        };
        assert!(matches!(alias, ReviewSessionError::WriterBusy { .. }));
        drop(first);
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn quality_review_writer_guard_shares_linked_worktree_owner() -> TestResult {
        let (root, workspace_dir, linked_path) = linked_initialized_repo("writer-guard-linked")?;
        let first = acquire_review_writer_guard(&workspace_dir, "sess-linked")?;
        let linked = match acquire_review_writer_guard(&linked_path, "sess-linked") {
            Ok(_) => return Err(std::io::Error::other("linked worktree guard was not busy").into()),
            Err(error) => error,
        };
        assert!(matches!(linked, ReviewSessionError::WriterBusy { .. }));
        drop(first);
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn review_writer_guard_uses_shared_lock_owner_metadata_without_truncating() -> TestResult {
        let (root, workspace_dir) = initialized_repo("writer-guard-owner")?;
        let first = acquire_review_writer_guard(&workspace_dir, "sess-owner")?;
        let busy = match acquire_review_writer_guard(&workspace_dir, "sess-owner") {
            Ok(_) => return Err(std::io::Error::other("second writer guard was not busy").into()),
            Err(error) => error,
        };
        assert!(matches!(busy, ReviewSessionError::WriterBusy { .. }));
        let message = busy.to_string();
        assert!(
            message.contains(&format!("pid={}", std::process::id())),
            "expected writer busy diagnostic to include owner pid, got: {message}"
        );
        let owner_path = match &busy {
            ReviewSessionError::WriterBusy { path, .. } => {
                crate::locks::owner_metadata_path_for(path)
            }
            _ => unreachable!("checked WriterBusy above"),
        };
        let owner_raw = fs::read_to_string(&owner_path)?;
        let owner: crate::locks::LockOwnerRecord = serde_json::from_str(&owner_raw)?;
        assert_eq!(owner.pid, std::process::id());
        drop(first);
        assert!(!owner_path.exists());
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn session_layout_manifest_and_runtime_round_trip() -> TestResult {
        let (root, workspace_dir) = workspace("layout")?;
        create(&root, &workspace_dir, "sess-a")?;
        let dir = review_session_dir(&workspace_dir, "sess-a");
        assert!(dir.join("manifest.json").exists());
        assert!(dir.join("journal.ndjson").exists());
        assert!(dir.join("runtime").is_dir());
        assert!(dir.join("logs").is_dir());

        update_review_session_runtime(UpdateReviewSessionRuntimeInput {
            workspace_dir: workspace_dir.to_path_buf(),
            session_id: "sess-a".to_owned(),
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::VdiffWorker,
                std::process::id(),
                "2026-08-14T01:00:00.000Z",
                "2026-08-14T01:00:05.000Z",
            ),
            now: Some("2026-08-14T01:00:05.000Z".to_owned()),
        })?;
        let snapshot = read_review_session_with_liveness(&workspace_dir, "sess-a", |pid| {
            pid == std::process::id()
        })?;
        let snapshot = snapshot.ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "review session was not found")
        })?;
        assert_eq!(snapshot.manifest.rev, 1);
        assert!(snapshot.alive);
        assert_eq!(
            snapshot
                .runtime
                .ok_or_else(|| std::io::Error::other("session runtime was missing"))?
                .kind,
            ReviewRuntimeKind::VdiffWorker
        );
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn structure_projection_sorts_and_filters_file_records() -> TestResult {
        let records = vec![
            serde_json::json!({
                "kind": "file",
                "path": "src\\b.ts",
                "cl": "cl-b",
                "action": "add",
                "additions": "0x10",
                "deletions": "0b11"
            }),
            serde_json::json!({
                "kind": "meta",
                "head": "HEAD"
            }),
            serde_json::json!({
                "kind": "file",
                "path": "src/a.ts",
                "cl": "",
                "action": "edit",
                "stats": {"additions": "0o10", "deletions": "1e2"}
            }),
            serde_json::json!({
                "kind": "file",
                "path": "src/c.ts",
                "cl": "cl-c",
                "action": "edit",
                "additions": "Infinity",
                "deletions": "not-a-number"
            }),
        ];
        let structure = build_review_session_structure(
            "s1",
            &records,
            Some("2026-08-14T02:00:00.000Z".to_owned()),
        )?;
        assert_eq!(structure.files.len(), 3);
        assert_eq!(structure.files[0].path, "src/a.ts");
        assert_eq!(structure.files[1].path, "src\\b.ts");
        assert_eq!(structure.files[2].path, "src/c.ts");
        assert_eq!(structure.files[0].additions, Some(8.0));
        assert_eq!(structure.files[0].deletions, Some(100.0));
        assert_eq!(structure.files[1].additions, Some(16.0));
        assert_eq!(structure.files[1].deletions, Some(3.0));
        assert_eq!(structure.files[2].additions, None);
        assert_eq!(structure.files[2].deletions, None);
        assert_eq!(
            filter_review_structure_files(&structure, Some("src/b.ts"))
                .first()
                .ok_or_else(|| std::io::Error::other("filtered file was missing"))?
                .path,
            "src\\b.ts"
        );
        Ok(())
    }

    #[test]
    fn default_timestamps_match_iso8601_utc_milliseconds() -> TestResult {
        let (root, workspace_dir) = workspace("timestamps")?;
        let created = create_review_session(CreateReviewSessionInput {
            workspace_dir: workspace_dir.to_path_buf(),
            repo_root: root.clone(),
            session_id: "timestamped".to_owned(),
            surface: ReviewSessionSurface::Vdiff,
            cwd: root.clone(),
            open_task_count: 0,
            title: None,
            now: None,
        })?;
        let manifest: ReviewSessionManifest = read_json(&manifest_path(&created.dir))?;
        assert_iso8601_utc_millis(&manifest.created_at);
        assert_iso8601_utc_millis(&manifest.updated_at);

        let structure = build_review_session_structure("timestamped", &[], None)?;
        assert_iso8601_utc_millis(&structure.generated_at);
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn linked_worktree_binding_uses_main_repository_workspace() -> TestResult {
        let (root, workspace_dir, linked_path) = linked_initialized_repo("linked-binding")?;
        let bound = try_bind_review_session(BindReviewSessionInput {
            session_id: "linked-vdiff".to_owned(),
            surface: ReviewSessionSurface::Vdiff,
            cwd: linked_path,
            repo_root_hint: None,
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::VdiffWorker,
                std::process::id(),
                "2026-08-14T02:00:00.000Z",
                "2026-08-14T02:00:00.000Z",
            ),
            records: None,
            open_task_count: 0,
            title: None,
            now: Some("2026-08-14T02:00:00.000Z".to_owned()),
            generated_at: None,
        })?
        .ok_or_else(|| std::io::Error::other("initialized linked worktree did not bind"))?;
        assert_eq!(bound.workspace_dir, workspace_dir);
        assert!(bound.session_dir.join("journal.ndjson").exists());
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn initialized_binding_and_dispose_are_ui_scoped() -> TestResult {
        let (root, _workspace_dir) = initialized_repo("binding")?;
        let bound = try_bind_review_session(BindReviewSessionInput {
            session_id: "vdiff-worker-9".to_owned(),
            surface: ReviewSessionSurface::Vdiff,
            cwd: root.clone(),
            repo_root_hint: None,
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::VdiffWorker,
                std::process::id(),
                "2026-08-14T02:00:00.000Z",
                "2026-08-14T02:00:00.000Z",
            ),
            records: None,
            open_task_count: 0,
            title: None,
            now: Some("2026-08-14T02:00:00.000Z".to_owned()),
            generated_at: None,
        })?
        .ok_or_else(|| std::io::Error::other("initialized workspace did not bind"))?;
        assert!(bound.session_dir.join("journal.ndjson").exists());
        let disposed = try_dispose_bound_review_session(Some(&bound))?;
        assert!(matches!(
            disposed,
            Some(DisposeReviewSessionOutcome::Deleted { .. })
        ));
        assert!(!bound.session_dir.exists());

        cleanup(&root);
        let (root, workspace_dir) = workspace("uninitialized")?;
        git2::Repository::init(&root)?;
        assert!(try_bind_review_session(BindReviewSessionInput {
            session_id: "tdiff-1".to_owned(),
            surface: ReviewSessionSurface::Tdiff,
            cwd: root.clone(),
            repo_root_hint: None,
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::TdiffProcess,
                std::process::id(),
                "2026-08-14T02:00:00.000Z",
                "2026-08-14T02:00:00.000Z",
            ),
            records: None,
            open_task_count: 0,
            title: None,
            now: None,
            generated_at: None,
        })?
        .is_none());
        assert!(!review_sessions_root(workspace_dir).exists());
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn reclaim_removes_dead_and_malformed_but_keeps_live() -> TestResult {
        let (root, workspace_dir) = workspace("reclaim")?;
        create(&root, &workspace_dir, "live-keep")?;
        update_review_session_runtime(UpdateReviewSessionRuntimeInput {
            workspace_dir: workspace_dir.to_path_buf(),
            session_id: "live-keep".to_owned(),
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::VdiffWorker,
                std::process::id(),
                "2026-08-14T03:00:00.000Z",
                "2026-08-14T03:00:00.000Z",
            ),
            now: None,
        })?;
        create(&root, &workspace_dir, "dead-delete")?;
        update_review_session_runtime(UpdateReviewSessionRuntimeInput {
            workspace_dir: workspace_dir.to_path_buf(),
            session_id: "dead-delete".to_owned(),
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::VdiffWorker,
                u32::MAX,
                "2026-08-14T03:00:00.000Z",
                "2026-08-14T03:00:00.000Z",
            ),
            now: None,
        })?;
        let malformed = review_session_dir(&workspace_dir, "broken");
        fs::create_dir_all(&malformed)?;
        fs::write(malformed.join("manifest.json"), b"{not-json\n")?;

        let scan = scan_review_sessions_for_reclaim_with_liveness(&workspace_dir, |pid| {
            pid == std::process::id()
        })?;
        assert_eq!(scan.live_count, 1);
        assert_eq!(scan.dead_count, 1);
        assert_eq!(scan.malformed_count, 1);
        let result = reclaim_review_sessions_with_liveness(&workspace_dir, true, |pid| {
            pid == std::process::id()
        })?;
        assert!(result.removed.contains(&"dead-delete".to_owned()));
        assert!(result.removed.contains(&"broken".to_owned()));
        assert!(review_session_dir(&workspace_dir, "live-keep").exists());
        assert!(!review_session_dir(&workspace_dir, "dead-delete").exists());
        assert!(!malformed.exists());
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn reclaim_propagates_manifest_read_errors() -> TestResult {
        let (root, workspace_dir) = workspace("reclaim-read-error")?;
        create(&root, &workspace_dir, "unreadable")?;
        let session_dir = review_session_dir(&workspace_dir, "unreadable");
        fs::remove_file(session_dir.join("manifest.json"))?;
        fs::create_dir(session_dir.join("manifest.json"))?;

        let error = match reclaim_review_sessions_with_liveness(&workspace_dir, true, |_| false) {
            Ok(_) => {
                return Err(std::io::Error::other("manifest read error was not surfaced").into())
            }
            Err(error) => error,
        };
        assert!(matches!(error, ReviewSessionError::Io { .. }));
        assert!(session_dir.exists());
        cleanup(&root);
        Ok(())
    }

    #[test]
    fn current_pid_liveness_uses_targeted_process_refresh() -> TestResult {
        assert!(default_is_process_alive(std::process::id()));
        assert!(!default_is_process_alive(0));
        Ok(())
    }

    #[test]
    fn sanitizer_collapses_disallowed_runs() -> TestResult {
        assert_eq!(sanitize_session_id("a / b"), "a-b");
        Ok(())
    }

    #[test]
    fn persistence_errors_and_session_paths_are_safe() -> TestResult {
        let (root, workspace_dir) = workspace("errors")?;
        let error = match update_review_session_runtime(UpdateReviewSessionRuntimeInput {
            workspace_dir: workspace_dir.to_path_buf(),
            session_id: "missing".to_owned(),
            runtime: ReviewSessionRuntimeInput::new(
                ReviewRuntimeKind::TdiffProcess,
                std::process::id(),
                "start",
                "heartbeat",
            ),
            now: None,
        }) {
            Ok(_) => {
                return Err(std::io::Error::other("missing session error was not surfaced").into())
            }
            Err(error) => error,
        };
        assert!(error.to_string().contains("manifest"));
        let escaped = review_session_dir(&workspace_dir, "..");
        assert_eq!(
            escaped.parent(),
            Some(review_sessions_root(&workspace_dir).as_path())
        );
        cleanup(&root);
        Ok(())
    }
}
