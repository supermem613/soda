use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::conflicts::{self, CarriedConflict};
use crate::git_engine::{GitMergeConflict, GitRepository, GitSignature};
use crate::sidecar;
use crate::stream::DEFAULT_STREAM;
use crate::workspace_init::{cli_workspace, WorkspaceContext};
use crate::workspace_paths::WorkspacePaths;

const MERGE_TRANSACTION_VERSION: u32 = 2;
const STREAM_REF_PREFIX: &str = "refs/sd/streams/";
const STREAMS_SCHEMA_VERSION: u32 = 4;

#[derive(Debug)]
pub enum MergeError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for MergeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for MergeError {}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MergeTransaction {
    pub version: u32,
    pub id: String,
    pub origin: String,
    #[serde(rename = "currentCommit")]
    pub current_commit: String,
    #[serde(rename = "incomingCommit")]
    pub incoming_commit: String,
    pub base: String,
    #[serde(rename = "partialTree")]
    pub partial_tree: String,
    #[serde(rename = "conflictPaths")]
    pub conflict_paths: Vec<String>,
    #[serde(rename = "targetRef")]
    pub target_ref: String,
    #[serde(rename = "sourceStream", skip_serializing_if = "Option::is_none")]
    pub source_stream: Option<String>,
    #[serde(rename = "touchedPaths", default)]
    pub touched_paths: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
struct StreamsState {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    streams: BTreeMap<String, StreamEntry>,
    current: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
struct StreamEntry {
    #[serde(default)]
    name: String,
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, MergeError> {
    let mode = parse_mode(args)?;
    let timestamp = timestamp_now()?;
    let context = cli_workspace(requested_root, timestamp)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    match mode {
        MergeMode::Start { source, force } => start(&context, &source, force),
        MergeMode::Continue => continue_merge(&context),
        MergeMode::Abort => abort_merge(&context),
    }
}

pub fn assert_no_active_merge(context: &WorkspaceContext) -> Result<(), MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    if transaction_path.exists() {
        let _ = read_transaction(&transaction_path)?;
        return Err(MergeError::Failed(
            "a stream merge is in progress; resolve it or run 'sd merge abort'".to_owned(),
        ));
    }
    let staged = context
        .repository
        .list_index_entries()
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| (1..=3).contains(&entry.stage))
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if !staged.is_empty() {
        return Err(MergeError::Failed(format!(
            "unresolved merge index stages remain for {}",
            staged.join(", ")
        )));
    }
    Ok(())
}

pub fn continue_from_submit(context: &WorkspaceContext) -> Result<Value, MergeError> {
    continue_merge(context)
}

fn start(context: &WorkspaceContext, source: &str, force: bool) -> Result<Value, MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    if transaction_path.exists() {
        let _ = read_transaction(&transaction_path)?;
        return Err(MergeError::Failed(
            "a stream merge is already in progress; finalize it before starting another".to_owned(),
        ));
    }
    assert_no_active_merge(context)?;

    let streams = read_streams(&paths)?;
    let current = streams
        .current
        .get(&context.worktree)
        .ok_or_else(|| MergeError::Failed("stream state has no current worktree".to_owned()))?;
    if current == DEFAULT_STREAM {
        return Err(MergeError::Failed(
            "'sd merge <stream>' merges into a named stream; switch to a named stream first"
                .to_owned(),
        ));
    }
    if source == current {
        return Err(MergeError::Invalid(format!(
            "cannot merge stream {source} into itself"
        )));
    }
    let source_entry = streams
        .streams
        .get(source)
        .ok_or_else(|| MergeError::Invalid(format!("unknown stream {source}")))?;
    if source_entry.name != source && !source_entry.name.is_empty() {
        return Err(MergeError::Failed(format!(
            "stream metadata name does not match {source}"
        )));
    }

    let current_ref = format!("{STREAM_REF_PREFIX}{current}");
    let source_ref = format!("{STREAM_REF_PREFIX}{source}");
    let current_target = direct_reference_target(&context.repository, &current_ref, current)?;
    let source_target = direct_reference_target(&context.repository, &source_ref, source)?;
    let head = context
        .repository
        .head_commit()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if head != current_target {
        return Err(MergeError::Failed(
            "current named stream reference and detached HEAD disagree".to_owned(),
        ));
    }
    if source_target == current_target {
        return Ok(status("up-to-date", current, source, 0));
    }
    if context
        .repository
        .is_ancestor(source_target, current_target)
        .map_err(|error| MergeError::Failed(error.to_string()))?
    {
        return Ok(status("ahead", current, source, 0));
    }

    let base = context
        .repository
        .merge_base(current_target, source_target)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let result = context
        .repository
        .merge_commits(base, current_target, source_target)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let timestamp = timestamp_now()?;
    let transaction = MergeTransaction {
        version: MERGE_TRANSACTION_VERSION,
        id: Uuid::new_v4().to_string(),
        origin: "stream-merge".to_owned(),
        current_commit: current_target.to_string(),
        incoming_commit: source_target.to_string(),
        base: base.to_string(),
        partial_tree: result.partial_tree.to_string(),
        conflict_paths: result
            .conflicts
            .iter()
            .map(|conflict| conflict.path.clone())
            .collect(),
        target_ref: current_ref,
        source_stream: Some(source.to_owned()),
        touched_paths: result.touched_paths.clone(),
        created_at: timestamp,
    };

    let conflict_records = result
        .conflicts
        .iter()
        .map(|conflict| conflict_record(conflict, current, source))
        .collect::<Vec<_>>();
    conflicts::write_conflict_store(&paths.conflicts_path(&context.worktree), conflict_records)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    sidecar::write_json_atomic(&transaction_path, &transaction)
        .map_err(|error| MergeError::Failed(error.to_string()))?;

    for write in &result.writes {
        materialize_write(
            &context.repo_root,
            &write.path,
            write.bytes.as_deref(),
            write.mode,
        )?;
    }
    for conflict in &result.conflicts {
        materialize_write(
            &context.repo_root,
            &conflict.path,
            Some(&conflict.marker_bytes),
            conflict.ours.mode.or(conflict.theirs.mode),
        )?;
    }

    let status_name = if result.conflicts.is_empty() {
        "merged"
    } else {
        "conflicted"
    };
    let _ = force;
    Ok(status(status_name, current, source, result.conflicts.len()))
}

fn continue_merge(context: &WorkspaceContext) -> Result<Value, MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let transaction = read_transaction(&transaction_path)?.ok_or_else(|| {
        MergeError::Failed(
            "no merge in progress to continue; run 'sd merge <stream>' first".to_owned(),
        )
    })?;
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (store, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "merge transaction exists but its conflict sidecar is missing".to_owned(),
        ));
    }
    if !store.conflicts.is_empty() {
        return Err(MergeError::Failed(format!(
            "cannot continue; unresolved conflicts remain in {}",
            store
                .conflicts
                .iter()
                .map(|conflict| conflict.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let staged = context
        .repository
        .list_index_entries()
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| (1..=3).contains(&entry.stage))
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if !staged.is_empty() {
        return Err(MergeError::Failed(format!(
            "cannot continue; unresolved index stages remain in {}",
            staged.join(", ")
        )));
    }
    for path in &transaction.conflict_paths {
        let bytes = context
            .repository
            .read_worktree_bytes(Path::new(path))
            .map_err(|error| MergeError::Failed(error.to_string()))?
            .ok_or_else(|| {
                MergeError::Failed(format!("resolved conflict path is missing: {path}"))
            })?;
        if contains_conflict_marker(&bytes) {
            return Err(MergeError::Failed(format!(
                "cannot continue; conflict markers remain in {path}"
            )));
        }
    }

    let current = parse_oid(&transaction.current_commit, "current merge commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "incoming merge commit")?;
    let reference = context
        .repository
        .resolve_reference(&transaction.target_ref)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if reference.target != Some(current) {
        return Err(MergeError::Failed(format!(
            "merge target {} changed while the merge was in progress",
            transaction.target_ref
        )));
    }
    let tree = context
        .repository
        .write_tree()
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let signature = configured_signature(context)?;
    let message = transaction
        .source_stream
        .as_deref()
        .map(|source| format!("Merge stream {source}"))
        .unwrap_or_else(|| "Merge stream".to_owned());
    let commit = context
        .repository
        .commit_object(tree, &[current, incoming], &message, &signature, &signature)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    context
        .repository
        .update_reference_cas(&transaction.target_ref, commit, Some(current))
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    clear_state(&paths, &context.worktree, &transaction_path)?;
    Ok(json!([{
        "status": "completed",
        "commit": commit.to_string(),
        "parents": [current.to_string(), incoming.to_string()],
        "stream": transaction.target_ref.trim_start_matches(STREAM_REF_PREFIX),
    }]))
}

fn abort_merge(context: &WorkspaceContext) -> Result<Value, MergeError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let transaction = read_transaction(&transaction_path)?.ok_or_else(|| {
        MergeError::Failed(
            "no merge in progress to abort; run 'sd merge <stream>' first".to_owned(),
        )
    })?;
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (_, existed) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "merge transaction exists but its conflict sidecar is missing".to_owned(),
        ));
    }

    let current = parse_oid(&transaction.current_commit, "current merge commit")?;
    let incoming = parse_oid(&transaction.incoming_commit, "incoming merge commit")?;
    let base = parse_oid(&transaction.base, "merge base")?;
    let touched = if transaction.touched_paths.is_empty() {
        union_changed_paths(&context.repository, base, current, incoming)?
    } else {
        transaction.touched_paths.clone()
    };
    for path in &touched {
        restore_path(&context.repo_root, &context.repository, current, path)?;
    }
    let current_tree = context
        .repository
        .commit_tree_id(current)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    context
        .repository
        .read_tree(current_tree)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    clear_state(&paths, &context.worktree, &transaction_path)?;
    Ok(json!([{
        "status": "aborted",
        "target": transaction.target_ref,
        "restored": touched,
    }]))
}

fn clear_state(
    paths: &WorkspacePaths,
    worktree: &str,
    transaction_path: &Path,
) -> Result<(), MergeError> {
    conflicts::write_conflict_store(&paths.conflicts_path(worktree), Vec::new())
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    fs::remove_file(transaction_path).map_err(|error| {
        MergeError::Failed(format!(
            "could not clear merge transaction {}: {error}",
            transaction_path.display()
        ))
    })?;
    Ok(())
}

fn read_transaction(path: &Path) -> Result<Option<MergeTransaction>, MergeError> {
    let fallback = MergeTransaction {
        version: MERGE_TRANSACTION_VERSION,
        id: String::new(),
        origin: String::new(),
        current_commit: String::new(),
        incoming_commit: String::new(),
        base: String::new(),
        partial_tree: String::new(),
        conflict_paths: Vec::new(),
        target_ref: String::new(),
        source_stream: None,
        touched_paths: Vec::new(),
        created_at: String::new(),
    };
    let (transaction, existed) = sidecar::read_json_strict(path, fallback)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Ok(None);
    }
    if transaction.version != MERGE_TRANSACTION_VERSION {
        return Err(MergeError::Failed(format!(
            "unsupported merge transaction version {} at {} (expected {})",
            transaction.version,
            path.display(),
            MERGE_TRANSACTION_VERSION
        )));
    }
    if transaction.id.trim().is_empty()
        || transaction.origin.trim().is_empty()
        || transaction.current_commit.trim().is_empty()
        || transaction.incoming_commit.trim().is_empty()
        || transaction.base.trim().is_empty()
        || transaction.partial_tree.trim().is_empty()
        || transaction.target_ref.trim().is_empty()
    {
        return Err(MergeError::Failed(format!(
            "merge transaction {} is incomplete",
            path.display()
        )));
    }
    let _ = parse_oid(&transaction.partial_tree, "merge partial tree")?;
    Ok(Some(transaction))
}

fn read_streams(paths: &WorkspacePaths) -> Result<StreamsState, MergeError> {
    let fallback = StreamsState {
        schema_version: STREAMS_SCHEMA_VERSION,
        streams: BTreeMap::new(),
        current: BTreeMap::new(),
    };
    let (state, existed) = sidecar::read_json_strict(&paths.streams_path(), fallback)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if !existed {
        return Err(MergeError::Failed(
            "named stream state is missing; run 'sd stream' first".to_owned(),
        ));
    }
    if state.schema_version != STREAMS_SCHEMA_VERSION {
        return Err(MergeError::Failed(format!(
            "unsupported stream state schema version {}",
            state.schema_version
        )));
    }
    Ok(state)
}

fn direct_reference_target(
    repository: &GitRepository,
    name: &str,
    label: &str,
) -> Result<Oid, MergeError> {
    let reference = repository
        .resolve_reference(name)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    reference.target.ok_or_else(|| {
        MergeError::Failed(format!(
            "stream {label} reference does not point directly to a commit"
        ))
    })
}

fn conflict_record(conflict: &GitMergeConflict, current: &str, source: &str) -> CarriedConflict {
    CarriedConflict {
        path: conflict.path.clone(),
        current_ref: Some(current.to_owned()),
        other_ref: Some(source.to_owned()),
        base: encode_optional(conflict.base.bytes.as_deref()),
        ours: encode_optional(conflict.ours.bytes.as_deref()),
        theirs: encode_optional(conflict.theirs.bytes.as_deref()),
        base_mode: conflict.base.mode,
        ours_mode: conflict.ours.mode,
        theirs_mode: conflict.theirs.mode,
        marker_bytes: Some(encode_base64(&conflict.marker_bytes)),
    }
}

fn configured_signature(context: &WorkspaceContext) -> Result<GitSignature, MergeError> {
    let name = context
        .repository
        .local_config_value("user.name")
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .ok_or_else(|| MergeError::Failed("repository user.name is not configured".to_owned()))?;
    let email = context
        .repository
        .local_config_value("user.email")
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .ok_or_else(|| MergeError::Failed("repository user.email is not configured".to_owned()))?;
    let timestamp_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| MergeError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_secs() as i64;
    Ok(GitSignature {
        name,
        email,
        timestamp_seconds,
        offset_minutes: 0,
    })
}

fn restore_path(
    repo_root: &Path,
    repository: &GitRepository,
    commit: Oid,
    relative: &str,
) -> Result<(), MergeError> {
    let path = Path::new(relative);
    let target = repo_root.join(path);
    let entry = repository
        .tree_path(commit, path)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    let Some(entry) = entry else {
        remove_worktree_path(&target)?;
        return Ok(());
    };
    let bytes = repository
        .read_blob(entry.oid)
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    materialize_write(repo_root, relative, Some(&bytes), Some(entry.mode))
}

fn materialize_write(
    repo_root: &Path,
    relative: &str,
    bytes: Option<&[u8]>,
    mode: Option<i32>,
) -> Result<(), MergeError> {
    #[cfg(not(unix))]
    let _ = mode;

    let path = repo_root.join(relative);
    match bytes {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    MergeError::Failed(format!(
                        "could not create merge parent {}: {error}",
                        parent.display()
                    ))
                })?;
            }
            if let Ok(metadata) = fs::symlink_metadata(&path) {
                if metadata.is_dir() {
                    return Err(MergeError::Failed(format!(
                        "merge path is a directory: {relative}"
                    )));
                }
            }
            fs::write(&path, bytes).map_err(|error| {
                MergeError::Failed(format!(
                    "could not materialize merge path {relative}: {error}"
                ))
            })?;
            #[cfg(unix)]
            if mode == Some(0o100755) {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&path)
                    .map_err(|error| MergeError::Failed(error.to_string()))?
                    .permissions();
                permissions.set_mode(0o755);
                fs::set_permissions(&path, permissions)
                    .map_err(|error| MergeError::Failed(error.to_string()))?;
            }
        }
        None => remove_worktree_path(&path)?,
    }
    Ok(())
}

fn remove_worktree_path(path: &Path) -> Result<(), MergeError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
    .map_err(|error| {
        MergeError::Failed(format!(
            "could not remove merge path {}: {error}",
            path.display()
        ))
    })
}

fn union_changed_paths(
    repository: &GitRepository,
    base: Oid,
    ours: Oid,
    theirs: Oid,
) -> Result<Vec<String>, MergeError> {
    let base_map = repository
        .list_tree(base)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let ours_map = repository
        .list_tree(ours)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let theirs_map = repository
        .list_tree(theirs)
        .map_err(|error| MergeError::Failed(error.to_string()))?
        .into_iter()
        .map(|entry| (entry.path, (entry.oid, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    let mut all = BTreeSet::new();
    all.extend(base_map.keys().cloned());
    all.extend(ours_map.keys().cloned());
    all.extend(theirs_map.keys().cloned());
    Ok(all
        .into_iter()
        .filter(|path| {
            base_map.get(path) != ours_map.get(path) || base_map.get(path) != theirs_map.get(path)
        })
        .collect())
}

fn parse_oid(value: &str, label: &str) -> Result<Oid, MergeError> {
    Oid::from_str(value)
        .map_err(|error| MergeError::Failed(format!("invalid {label} {value}: {error}")))
}

fn contains_conflict_marker(bytes: &[u8]) -> bool {
    bytes
        .windows(7)
        .any(|window| matches!(window, b"<<<<<<<" | b"=======" | b">>>>>>>"))
}

fn encode_optional(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(encode_base64)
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
        encoded.push(if chunk.len() > 1 {
            ALPHABET[((value >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            ALPHABET[(value & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    encoded
}

fn timestamp_now() -> Result<String, MergeError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .map_err(|_| MergeError::Failed("system clock is before Unix epoch".to_owned()))
}

fn status(status: &str, stream: &str, source: &str, conflicts: usize) -> Value {
    json!([{
        "status": status,
        "stream": stream,
        "source": source,
        "conflicts": conflicts,
    }])
}

enum MergeMode {
    Start { source: String, force: bool },
    Continue,
    Abort,
}

fn parse_mode(args: &[String]) -> Result<MergeMode, MergeError> {
    if args.is_empty() {
        return Err(MergeError::Invalid(
            "usage: merge <stream> [-f] | merge continue | merge abort".to_owned(),
        ));
    }
    if args == ["continue"] || args == ["--continue"] {
        return Ok(MergeMode::Continue);
    }
    if args == ["abort"] || args == ["--abort"] {
        return Ok(MergeMode::Abort);
    }
    let mut source = None;
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "-f" | "--force" if source.is_some() || !force => force = true,
            value if !value.starts_with('-') && source.is_none() => source = Some(value.to_owned()),
            _ => {
                return Err(MergeError::Invalid(
                    "usage: merge <stream> [-f] | merge continue | merge abort".to_owned(),
                ));
            }
        }
    }
    source
        .map(|source| MergeMode::Start { source, force })
        .ok_or_else(|| {
            MergeError::Invalid(
                "usage: merge <stream> [-f] | merge continue | merge abort".to_owned(),
            )
        })
}
