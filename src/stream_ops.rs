use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use crate::git_engine::{GitRepository, GitSignature};
use crate::sidecar::{self, OpenedFile, PendingChangelist, PendingState};
use crate::stream;
use crate::workspace::classify_workspace_file;
use crate::workspace_init::{cli_workspace, WorkspaceContext};
use crate::workspace_paths::WorkspacePaths;

const DEFAULT_STREAM: &str = "default";
const STREAM_SCHEMA_VERSION: u32 = 4;
const STREAM_REF_PREFIX: &str = "refs/sd/streams/";
const COMPACT_WARN_BYTES: usize = 50 * 1024 * 1024;
const COMPACT_HARD_BYTES: usize = 100 * 1024 * 1024;

#[derive(Debug)]
pub enum StreamOpsError {
    Invalid(String),
    Failed(String),
}

impl std::fmt::Display for StreamOpsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for StreamOpsError {}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct StreamsState {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    streams: BTreeMap<String, StreamEntry>,
    current: BTreeMap<String, String>,
    #[serde(rename = "defaultBranch", skip_serializing_if = "Option::is_none")]
    default_branch: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct StreamEntry {
    #[serde(default)]
    name: String,
    #[serde(rename = "createdAt", default)]
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<String>,
    #[serde(rename = "remoteBranch", skip_serializing_if = "Option::is_none")]
    remote_branch: Option<String>,
    #[serde(rename = "lastPushedTip", skip_serializing_if = "Option::is_none")]
    last_pushed_tip: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug)]
struct CompactOptions {
    dry_run: bool,
    force: bool,
    reason: Option<String>,
    base: Option<String>,
    threshold: usize,
}

#[derive(Clone, Debug)]
struct RewindOptions {
    dry_run: bool,
    force: bool,
    specs: Vec<String>,
}

pub fn run(command: &str, args: &[String], requested_root: &Path) -> Result<Value, StreamOpsError> {
    let timestamp = timestamp_now()?;
    let context = cli_workspace(requested_root, timestamp.clone())
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    match command {
        "rewind" => run_rewind(&context, args, requested_root, &timestamp),
        "clean" => run_clean(&context, args, &timestamp),
        _ => Err(StreamOpsError::Invalid(format!(
            "unsupported stream operation '{command}'"
        ))),
    }
}

pub fn run_stream(args: &[String], requested_root: &Path) -> Result<Value, StreamOpsError> {
    if args.first().is_some_and(|arg| arg == "compact") {
        let timestamp = timestamp_now()?;
        let context = cli_workspace(requested_root, timestamp.clone())
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
        return run_compact(&context, &args[1..], &timestamp);
    }

    guard_sidequest_switch(args, requested_root)?;
    stream::run(args, requested_root).map_err(|error| match error {
        stream::StreamError::Invalid(message) => StreamOpsError::Invalid(message),
        stream::StreamError::Failed(message) => StreamOpsError::Failed(message),
    })
}

fn timestamp_now() -> Result<String, StreamOpsError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .map_err(|_| StreamOpsError::Failed("system clock is before Unix epoch".to_owned()))
}

fn load_streams(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<(StreamsState, PathBuf), StreamOpsError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let state_path = paths.streams_path();
    let branch = context
        .repository
        .info()
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let mut streams = BTreeMap::new();
    streams.insert(
        DEFAULT_STREAM.to_owned(),
        StreamEntry {
            name: DEFAULT_STREAM.to_owned(),
            created_at: timestamp.to_owned(),
            tip: None,
            remote: None,
            remote_branch: None,
            last_pushed_tip: None,
            extra: BTreeMap::new(),
        },
    );
    let mut current = BTreeMap::new();
    current.insert(context.worktree.clone(), DEFAULT_STREAM.to_owned());
    let fallback = StreamsState {
        schema_version: STREAM_SCHEMA_VERSION,
        streams,
        current,
        default_branch: branch,
        extra: BTreeMap::new(),
    };
    let (mut state, existed) = sidecar::read_json_strict(&state_path, fallback)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    if state.schema_version != STREAM_SCHEMA_VERSION {
        return Err(StreamOpsError::Failed(format!(
            "unsupported stream state schema version {} at {}",
            state.schema_version,
            state_path.display()
        )));
    }
    state
        .streams
        .entry(DEFAULT_STREAM.to_owned())
        .or_insert_with(|| StreamEntry {
            name: DEFAULT_STREAM.to_owned(),
            created_at: timestamp.to_owned(),
            tip: None,
            remote: None,
            remote_branch: None,
            last_pushed_tip: None,
            extra: BTreeMap::new(),
        });
    state
        .current
        .entry(context.worktree.clone())
        .or_insert_with(|| DEFAULT_STREAM.to_owned());
    for (name, entry) in &mut state.streams {
        if entry.name.is_empty() {
            entry.name = name.clone();
        }
    }
    if state.default_branch.is_none() {
        state.default_branch = context
            .repository
            .local_config_value("init.defaultBranch")
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?
            .or_else(|| {
                context
                    .repository
                    .info()
                    .head_name
                    .as_deref()
                    .and_then(|name| name.strip_prefix("refs/heads/"))
                    .map(str::to_owned)
            });
    }
    if !existed {
        sidecar::write_json_atomic(&state_path, &state)
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    }
    Ok((state, state_path))
}

fn current_stream<'a>(
    state: &'a StreamsState,
    context: &WorkspaceContext,
) -> Result<&'a str, StreamOpsError> {
    state
        .current
        .get(&context.worktree)
        .map(String::as_str)
        .ok_or_else(|| {
            StreamOpsError::Failed(format!(
                "stream state has no current worktree {}",
                context.worktree
            ))
        })
}

fn run_compact(
    context: &WorkspaceContext,
    args: &[String],
    timestamp: &str,
) -> Result<Value, StreamOpsError> {
    let options = parse_compact_options(args)?;
    if !options.dry_run && options.reason.is_none() && !options.force {
        return Err(StreamOpsError::Invalid(
            "stream compact requires -d <text> (or pass -n to preview)".to_owned(),
        ));
    }
    let pending = context
        .store
        .read(timestamp.to_owned())
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let opened = pending
        .changelists
        .values()
        .map(|changelist| changelist.files.len())
        .sum::<usize>();
    if opened > 0 {
        return Err(StreamOpsError::Failed(format!(
            "{opened} opened file(s) block stream compact"
        )));
    }
    if !context
        .repository
        .worktree_status()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
        .is_empty()
    {
        return Err(StreamOpsError::Failed(
            "dirty worktree blocks stream compact".to_owned(),
        ));
    }

    let (mut state, state_path) = load_streams(context, timestamp)?;
    let current = current_stream(&state, context)?.to_owned();
    let entry = state.streams.get(&current).ok_or_else(|| {
        StreamOpsError::Failed(format!("stream state points to missing stream {current}"))
    })?;
    let head = context
        .repository
        .head_commit()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let target_ref = if let Some(head_name) = context.repository.info().head_name.as_deref() {
        head_name.to_owned()
    } else if current == DEFAULT_STREAM {
        return Err(StreamOpsError::Failed(
            "cannot compact on detached HEAD outside a named stream".to_owned(),
        ));
    } else {
        format!("{STREAM_REF_PREFIX}{current}")
    };
    let base = resolve_compact_base(context, entry, &state, &options)?;
    if !context
        .repository
        .is_ancestor(base, head)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
    {
        return Err(StreamOpsError::Failed(format!(
            "base {base} is not an ancestor of HEAD {head}"
        )));
    }
    let dropped_commits = context
        .repository
        .rev_list_count(base, head)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    if dropped_commits == 0 {
        return Err(StreamOpsError::Failed(
            "nothing to compact; no commits in base..HEAD".to_owned(),
        ));
    }
    let oversized = oversized_objects(&context.repository, base, head, options.threshold)?;
    let tree = context
        .repository
        .commit_tree_id(head)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let output_base = json!({
        "op": "stream-compact",
        "stream": current,
        "dryRun": options.dry_run,
        "base": base.to_string(),
        "oldTip": head.to_string(),
        "newTip": Value::Null,
        "tree": tree.to_string(),
        "droppedCommits": dropped_commits,
        "oversizedObjects": oversized,
        "recoveryRef": Value::Null,
    });
    if options.dry_run {
        return Ok(output_base);
    }

    context
        .repository
        .require_commit_allowed()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let reason = options
        .reason
        .clone()
        .unwrap_or_else(|| "forced stream compact".to_owned());
    let name = context
        .repository
        .local_config_value("user.name")
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
        .ok_or_else(|| {
            StreamOpsError::Failed("repository user.name is not configured".to_owned())
        })?;
    let email = context
        .repository
        .local_config_value("user.email")
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
        .ok_or_else(|| {
            StreamOpsError::Failed("repository user.email is not configured".to_owned())
        })?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StreamOpsError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_secs() as i64;
    let signature = GitSignature {
        name,
        email,
        timestamp_seconds: seconds,
        offset_minutes: 0,
    };
    let new_tip = context
        .repository
        .commit_object(
            tree,
            &[base],
            &format!("sd stream compact: {reason}"),
            &signature,
            &signature,
        )
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let stamp = format!("{timestamp}-{}", new_tip);
    let recovery_ref = format!("refs/sd/recovery/stream-compact/{stamp}");
    let recovery_path = compact_recovery_path(context, &current, timestamp)?;
    let mut recovery = output_base.clone();
    recovery["newTip"] = json!(new_tip.to_string());
    recovery["recoveryRef"] = json!(recovery_ref);
    recovery["reason"] = json!(reason);
    recovery["createdAt"] = json!(timestamp);
    sidecar::write_json_atomic(&recovery_path, &recovery)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    context
        .repository
        .update_reference_no_deref(&recovery_ref, head, None)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    if let Err(error) = context
        .repository
        .update_reference_cas(&target_ref, new_tip, Some(head))
    {
        return Err(StreamOpsError::Failed(format!(
            "stream compact could not update {target_ref}: {error}; recovery ref {recovery_ref} preserves {head}"
        )));
    }
    if current != DEFAULT_STREAM {
        if let Some(entry) = state.streams.get_mut(&current) {
            entry.tip = Some(new_tip.to_string());
        }
    }
    sidecar::write_json_atomic(&state_path, &state)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    recovery["recoveryPath"] = json!(recovery_path);
    Ok(recovery)
}

fn parse_compact_options(args: &[String]) -> Result<CompactOptions, StreamOpsError> {
    let mut options = CompactOptions {
        dry_run: false,
        force: false,
        reason: None,
        base: None,
        threshold: COMPACT_WARN_BYTES,
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-n" | "--dry-run" => options.dry_run = true,
            "-f" | "--force" => options.force = true,
            "-d" | "--description" => {
                index += 1;
                options.reason = Some(required_arg(args, index, "-d")?);
            }
            "-b" | "--base" => {
                index += 1;
                options.base = Some(required_arg(args, index, "-b")?);
            }
            "-t" | "--threshold" => {
                index += 1;
                let value = required_arg(args, index, "-t")?;
                options.threshold = value.parse::<usize>().map_err(|_| {
                    StreamOpsError::Invalid(
                        "compact threshold must be a positive byte count".to_owned(),
                    )
                })?;
                if options.threshold == 0 {
                    return Err(StreamOpsError::Invalid(
                        "compact threshold must be a positive byte count".to_owned(),
                    ));
                }
            }
            value => {
                return Err(StreamOpsError::Invalid(format!(
                    "unknown stream compact option '{value}'"
                )));
            }
        }
        index += 1;
    }
    Ok(options)
}

fn required_arg(args: &[String], index: usize, flag: &str) -> Result<String, StreamOpsError> {
    args.get(index)
        .filter(|value| !value.starts_with('-'))
        .cloned()
        .ok_or_else(|| StreamOpsError::Invalid(format!("option {flag} requires a value")))
}

fn resolve_compact_base(
    context: &WorkspaceContext,
    entry: &StreamEntry,
    state: &StreamsState,
    options: &CompactOptions,
) -> Result<Oid, StreamOpsError> {
    if let Some(base) = options.base.as_deref() {
        return context
            .repository
            .resolve_commitish(base)
            .map_err(|error| StreamOpsError::Failed(error.to_string()));
    }
    if let Some(base) = entry.last_pushed_tip.as_deref() {
        return context
            .repository
            .resolve_commitish(base)
            .map_err(|error| StreamOpsError::Failed(error.to_string()));
    }
    if let Some(branch) = entry.remote_branch.as_deref() {
        let remote = entry.remote.as_deref().unwrap_or("origin");
        if let Ok(base) = context
            .repository
            .resolve_commitish(&format!("refs/remotes/{remote}/{branch}"))
        {
            return Ok(base);
        }
    }
    if let Ok(base) = context.repository.resolve_commitish("@{upstream}") {
        return Ok(base);
    }
    let branch = state.default_branch.as_deref().ok_or_else(|| {
        StreamOpsError::Failed(
            "stream compact needs a base tip (upstream, lastPushedTip, or -b)".to_owned(),
        )
    })?;
    context
        .repository
        .resolve_commitish(&format!("refs/remotes/origin/{branch}"))
        .map_err(|error| {
            StreamOpsError::Failed(format!(
                "stream compact needs a base tip (upstream, lastPushedTip, or -b): {error}"
            ))
        })
}

fn oversized_objects(
    repository: &GitRepository,
    base: Oid,
    head: Oid,
    threshold: usize,
) -> Result<Vec<Value>, StreamOpsError> {
    let objects = repository
        .list_objects(base, head)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let blob_objects = objects
        .iter()
        .filter(|object| object.path.is_some())
        .map(|object| object.oid)
        .collect::<Vec<_>>();
    let sizes = repository
        .object_sizes(&blob_objects)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let mut result = objects
        .into_iter()
        .filter_map(|object| {
            let bytes = sizes.get(&object.oid).copied()?;
            (bytes >= threshold).then(|| {
                json!({
                    "oid": object.oid.to_string(),
                    "path": object.path,
                    "bytes": bytes,
                    "severity": if bytes >= COMPACT_HARD_BYTES { "block" } else { "warn" },
                })
            })
        })
        .collect::<Vec<_>>();
    result.sort_by(|left, right| left["path"].to_string().cmp(&right["path"].to_string()));
    Ok(result)
}

fn compact_recovery_path(
    context: &WorkspaceContext,
    stream_name: &str,
    timestamp: &str,
) -> Result<PathBuf, StreamOpsError> {
    let root = context
        .profile_dir
        .as_ref()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
        .clone()
        .unwrap_or_else(|| context.store.workspace_root().join("recovery"));
    let safe_name = stream_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    Ok(root
        .join("stream-compact-recovery")
        .join(format!("stream-compact-{safe_name}-{timestamp}.json")))
}

fn parse_rewind_options(args: &[String]) -> Result<RewindOptions, StreamOpsError> {
    let mut options = RewindOptions {
        dry_run: false,
        force: false,
        specs: Vec::new(),
    };
    let mut after_options = false;
    for value in args {
        if !after_options && (value == "-n" || value == "--dry-run") {
            options.dry_run = true;
        } else if !after_options && (value == "-f" || value == "--force") {
            options.force = true;
        } else if value == "--" {
            after_options = true;
        } else if value.starts_with('-') && !after_options {
            return Err(StreamOpsError::Invalid(format!(
                "unknown rewind option '{value}'"
            )));
        } else {
            options.specs.push(value.clone());
        }
    }
    if options.specs.is_empty() {
        return Err(StreamOpsError::Invalid(
            "usage: rewind [-n] [-f] <path-or-pattern>...".to_owned(),
        ));
    }
    Ok(options)
}

fn run_rewind(
    context: &WorkspaceContext,
    args: &[String],
    requested_root: &Path,
    timestamp: &str,
) -> Result<Value, StreamOpsError> {
    let options = parse_rewind_options(args)?;
    let invocation_prefix = invocation_prefix(requested_root, &context.repo_root)?;
    let mut selected = BTreeMap::new();
    for raw_spec in options.specs {
        let (path_spec, revision) = split_revision(&raw_spec);
        let path_spec = make_repo_relative_spec(path_spec, &invocation_prefix)?;
        let revision = revision.unwrap_or_else(|| "HEAD".to_owned());
        let target = context
            .repository
            .resolve_commitish(&revision)
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
        let target_paths = context
            .repository
            .list_tree(target)
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?
            .into_iter()
            .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        let matches = expand_rewind_spec(&path_spec, &target_paths);
        if matches.is_empty() {
            return Err(StreamOpsError::Invalid(format!(
                "rewind pathspec '{raw_spec}' matched no tracked files"
            )));
        }
        for path in matches {
            selected.insert(path, (revision.clone(), target));
        }
    }
    let pending = context
        .store
        .read(timestamp.to_owned())
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let opened = opened_paths(&pending);
    if !options.force {
        if let Some(path) = selected.keys().find(|path| opened.contains(*path)) {
            return Err(StreamOpsError::Failed(format!(
                "opened file {path} blocks rewind; use -f to force"
            )));
        }
    }
    let records = selected
        .iter()
        .map(|(path, (revision, target))| {
            json!({
                "path": path,
                "status": if options.dry_run { "preview" } else { "rewound" },
                "rev": revision,
                "commit": target.to_string(),
            })
        })
        .collect::<Vec<_>>();
    if options.dry_run {
        return Ok(Value::Array(records));
    }

    let head = context
        .repository
        .head_commit()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let head_paths = context
        .repository
        .list_tree(head)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
        .map(|entry| entry.path)
        .collect::<BTreeSet<_>>();
    let mut original = BTreeMap::new();
    for path in selected.keys() {
        let absolute = context.repo_root.join(path);
        let bytes = match fs::read(&absolute) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(StreamOpsError::Failed(format!(
                    "could not read rewind source {}: {error}",
                    absolute.display()
                )));
            }
        };
        original.insert(path.clone(), bytes);
    }
    let mut applied = Vec::new();
    for (path, (_, target)) in &selected {
        if let Err(error) = context.repository.checkout_path_at(*target, path) {
            rollback_rewind(context, head, &applied, &original)?;
            return Err(StreamOpsError::Failed(error.to_string()));
        }
        applied.push(path.clone());
    }
    if let Err(error) =
        reconcile_rewind_pending(context, pending, &selected, &head_paths, timestamp)
    {
        rollback_rewind(context, head, &applied, &original)?;
        return Err(error);
    }
    Ok(Value::Array(records))
}

fn split_revision(spec: &str) -> (&str, Option<String>) {
    let Some(index) = spec.rfind('@') else {
        return (spec, None);
    };
    if index == 0 || index + 1 >= spec.len() {
        return (spec, None);
    }
    (&spec[..index], Some(spec[index + 1..].to_owned()))
}

fn invocation_prefix(requested_root: &Path, repo_root: &Path) -> Result<String, StreamOpsError> {
    let requested_root = fs::canonicalize(requested_root).map_err(|error| {
        StreamOpsError::Failed(format!("could not resolve command path: {error}"))
    })?;
    let repo_root = fs::canonicalize(repo_root).map_err(|error| {
        StreamOpsError::Failed(format!("could not resolve repository path: {error}"))
    })?;
    let relative = requested_root.strip_prefix(&repo_root).map_err(|_| {
        StreamOpsError::Invalid("command path is outside the repository worktree".to_owned())
    })?;
    Ok(path_to_git(relative))
}

fn make_repo_relative_spec(spec: &str, prefix: &str) -> Result<String, StreamOpsError> {
    let path = Path::new(spec);
    if path.is_absolute() {
        return Err(StreamOpsError::Invalid(
            "rewind paths must be inside the repository worktree".to_owned(),
        ));
    }
    let spec = spec.replace('\\', "/");
    let spec = spec.trim_start_matches("./");
    if spec == "." || spec.is_empty() {
        return Ok(if prefix.is_empty() {
            ".".to_owned()
        } else {
            format!("{prefix}/.")
        });
    }
    if prefix.is_empty() {
        Ok(spec.to_owned())
    } else {
        Ok(format!("{prefix}/{spec}"))
    }
}

fn expand_rewind_spec(spec: &str, paths: &[String]) -> Vec<String> {
    let mut result = paths
        .iter()
        .filter(|path| {
            let path = path.as_str();
            if spec == "." || spec.ends_with("/.") {
                let prefix = spec.trim_end_matches("/.");
                return prefix.is_empty() || path.starts_with(&format!("{prefix}/"));
            }
            let normalized = spec.trim_end_matches('/');
            if normalized.contains('*') || normalized.contains('?') {
                return glob_match(normalized, path);
            }
            path == normalized || path.starts_with(&format!("{normalized}/"))
        })
        .cloned()
        .collect::<Vec<_>>();
    result.sort();
    result.dedup();
    result
}

fn glob_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let mut table = vec![vec![false; value.len() + 1]; pattern.len() + 1];
    table[0][0] = true;
    for index in 1..=pattern.len() {
        if pattern[index - 1] == b'*' {
            table[index][0] = table[index - 1][0];
        }
    }
    for row in 1..=pattern.len() {
        for column in 1..=value.len() {
            table[row][column] = match pattern[row - 1] {
                b'*' => table[row - 1][column] || table[row][column - 1],
                b'?' => table[row - 1][column - 1],
                character => table[row - 1][column - 1] && character == value[column - 1],
            };
        }
    }
    table[pattern.len()][value.len()]
}

fn path_to_git(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn opened_paths(pending: &PendingState) -> BTreeSet<String> {
    pending
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .map(|file| file.workspace_path.replace('\\', "/"))
        .collect()
}

fn reconcile_rewind_pending(
    context: &WorkspaceContext,
    mut pending: PendingState,
    selected: &BTreeMap<String, (String, Oid)>,
    head_paths: &BTreeSet<String>,
    timestamp: &str,
) -> Result<(), StreamOpsError> {
    let already_open = opened_paths(&pending);
    let changelist = pending
        .changelists
        .entry("default".to_owned())
        .or_insert_with(|| PendingChangelist {
            description: String::new(),
            files: Vec::new(),
            created_at: timestamp.to_owned(),
            updated_at: timestamp.to_owned(),
            blocks: None,
        });
    for path in selected.keys() {
        if already_open.contains(path) {
            continue;
        }
        let file_type = classify_workspace_file(context.repo_root.join(path))
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
        changelist.files.push(OpenedFile {
            workspace_path: path.clone(),
            depot_path: format!("//depot/{path}"),
            action: if head_paths.contains(path) {
                "edit"
            } else {
                "add"
            }
            .to_owned(),
            file_type: file_type.as_str().to_owned(),
            have_rev: "rewind".to_owned(),
            opened_at: timestamp.to_owned(),
            auto: Some(true),
            moved_from: None,
        });
    }
    changelist.updated_at = timestamp.to_owned();
    sidecar::write_pending(&context.store.pending_path(), &pending)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))
}

fn rollback_rewind(
    context: &WorkspaceContext,
    head: Oid,
    applied: &[String],
    original: &BTreeMap<String, Option<Vec<u8>>>,
) -> Result<(), StreamOpsError> {
    for path in applied {
        context
            .repository
            .checkout_path_at(head, path)
            .map_err(|error| StreamOpsError::Failed(format!("rewind rollback failed: {error}")))?;
        let absolute = context.repo_root.join(path);
        if let Some(bytes) = original.get(path).and_then(Clone::clone) {
            fs::write(&absolute, bytes).map_err(|error| {
                StreamOpsError::Failed(format!(
                    "rewind rollback failed for {}: {error}",
                    absolute.display()
                ))
            })?;
        } else if absolute.exists() {
            fs::remove_file(&absolute).map_err(|error| {
                StreamOpsError::Failed(format!(
                    "rewind rollback failed for {}: {error}",
                    absolute.display()
                ))
            })?;
        }
    }
    Ok(())
}

fn parse_clean_options(args: &[String]) -> Result<(bool, bool), StreamOpsError> {
    let mut dry_run = false;
    let mut include_ignored = false;
    for value in args {
        match value.as_str() {
            "-n" | "--dry-run" => dry_run = true,
            "-x" | "--ignored" => include_ignored = true,
            _ => {
                return Err(StreamOpsError::Invalid(format!(
                    "unknown clean option '{value}'"
                )));
            }
        }
    }
    Ok((dry_run, include_ignored))
}

fn run_clean(
    context: &WorkspaceContext,
    args: &[String],
    timestamp: &str,
) -> Result<Value, StreamOpsError> {
    let (dry_run, include_ignored) = parse_clean_options(args)?;
    let candidates = context
        .repository
        .untracked_paths(include_ignored)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let protected_roots = clean_protected_roots(context)?;
    let mut paths = BTreeSet::new();
    for candidate in candidates {
        expand_clean_path(&context.repo_root, &candidate, &mut paths, &protected_roots)?;
    }
    let mut dir_set = BTreeSet::new();
    collect_cleanable_dirs(
        context,
        &context.repo_root,
        "",
        include_ignored,
        &paths,
        &protected_roots,
        &mut dir_set,
    )?;
    let planned = paths.into_iter().collect::<Vec<_>>();
    let planned_dirs = dir_set.into_iter().collect::<Vec<_>>();
    let recovery_path = if planned.is_empty() {
        None
    } else {
        Some(clean_recovery_path(context, timestamp)?)
    };
    if dry_run {
        return Ok(json!({
            "dryRun": true,
            "includeIgnored": include_ignored,
            "planned": planned,
            "plannedDirs": planned_dirs,
            "removed": [],
            "removedDirs": [],
            "recovery": recovery_path,
            "count": planned.len(),
        }));
    }
    let mut removed: Vec<String> = Vec::new();
    if let Some(recovery_path) = &recovery_path {
        if let Some(parent) = recovery_path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                StreamOpsError::Failed(format!(
                    "could not create clean recovery directory {}: {error}",
                    parent.display()
                ))
            })?;
        }
        let mut records = Vec::new();
        for path in &planned {
            let bytes = fs::read(context.repo_root.join(path)).map_err(|error| {
                StreamOpsError::Failed(format!("could not archive clean path {path}: {error}"))
            })?;
            let file_type = if std::str::from_utf8(&bytes).is_ok() {
                DpkFileType::Text
            } else {
                DpkFileType::Binary
            };
            records.push(DpkRecord::new(
                records.len() as u32 + 1,
                DpkAction::Add,
                file_type,
                format!("//depot/{path}"),
                0,
                path,
                None,
                Some(bytes),
                None,
            ));
        }
        let manifest = DpkManifest::new(
            "",
            "",
            "",
            timestamp.parse::<i64>().unwrap_or(0),
            vec!["sd clean recovery".to_owned()],
            records,
        );
        dpk::write_archive(recovery_path, &manifest)
            .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
        for path in &planned {
            if let Err(error) = fs::remove_file(context.repo_root.join(path)) {
                let original_failure = format!(
                    "clean failed after recovery archive {}: {error}",
                    recovery_path.display()
                );
                for restored in &removed {
                    let bytes = archive_bytes(&manifest, restored).map_err(|rollback| {
                        StreamOpsError::Failed(format!(
                            "{original_failure}; rollback failed for {restored}: {rollback}"
                        ))
                    })?;
                    fs::write(context.repo_root.join(restored), bytes).map_err(|rollback| {
                        StreamOpsError::Failed(format!(
                            "{original_failure}; rollback failed for {restored}: {rollback}"
                        ))
                    })?;
                }
                return Err(StreamOpsError::Failed(original_failure));
            }
            removed.push(path.clone());
        }
    }
    let removed_dirs = remove_planned_directories(&context.repo_root, &planned_dirs)?;
    Ok(json!({
        "dryRun": false,
        "includeIgnored": include_ignored,
        "planned": planned,
        "plannedDirs": planned_dirs,
        "removed": removed,
        "removedDirs": removed_dirs,
        "recovery": recovery_path,
        "count": removed.len(),
    }))
}

fn expand_clean_path(
    repo_root: &Path,
    candidate: &str,
    paths: &mut BTreeSet<String>,
    protected_roots: &[String],
) -> Result<(), StreamOpsError> {
    let normalized = candidate.replace('\\', "/");
    if protected_path(&normalized, protected_roots) {
        return Ok(());
    }
    let absolute = repo_root.join(&normalized);
    let metadata = fs::symlink_metadata(&absolute).map_err(|error| {
        StreamOpsError::Failed(format!(
            "could not inspect clean path {normalized}: {error}"
        ))
    })?;
    if metadata.file_type().is_symlink() {
        return Err(StreamOpsError::Failed(format!(
            "clean refuses symlink path {normalized}"
        )));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(&absolute).map_err(|error| {
            StreamOpsError::Failed(format!(
                "could not enumerate clean path {normalized}: {error}"
            ))
        })? {
            let entry = entry.map_err(|error| StreamOpsError::Failed(error.to_string()))?;
            let child = if normalized.is_empty() {
                entry.file_name().to_string_lossy().into_owned()
            } else {
                format!("{normalized}/{}", entry.file_name().to_string_lossy())
            };
            expand_clean_path(repo_root, &child, paths, protected_roots)?;
        }
    } else if metadata.is_file() {
        paths.insert(normalized);
    }
    Ok(())
}

fn protected_path(path: &str, protected_roots: &[String]) -> bool {
    (path == ".sd" || path.starts_with(".sd/") || path == ".git" || path.starts_with(".git/"))
        || protected_roots
            .iter()
            .any(|root| path == root || path.starts_with(&format!("{root}/")))
}

fn clean_protected_roots(context: &WorkspaceContext) -> Result<Vec<String>, StreamOpsError> {
    let Some(profile_dir) = context
        .profile_dir
        .as_ref()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
    else {
        return Ok(Vec::new());
    };
    let profile_dir = if profile_dir.is_absolute() {
        profile_dir.clone()
    } else {
        context.repo_root.join(profile_dir)
    };
    let relative = crate::git_engine::rel_repo_path(&profile_dir, &context.repo_root);
    if relative.is_empty() || relative == "." || relative == ".." || relative.starts_with("../") {
        Ok(Vec::new())
    } else {
        Ok(vec![relative])
    }
}

fn clean_recovery_path(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<PathBuf, StreamOpsError> {
    let root = context
        .profile_dir
        .as_ref()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
        .clone()
        .unwrap_or_else(|| context.store.workspace_root().join("recovery"));
    let safe_worktree = context
        .worktree
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    Ok(root
        .join("clean-recovery")
        .join(format!("clean-{safe_worktree}-{timestamp}.dpk")))
}

fn archive_bytes(manifest: &DpkManifest, path: &str) -> Result<Vec<u8>, StreamOpsError> {
    manifest
        .records
        .iter()
        .find(|record| record.mapped_path == path)
        .ok_or_else(|| {
            StreamOpsError::Failed(format!(
                "clean rollback archive is missing record for {path}"
            ))
        })?
        .changed
        .clone()
        .ok_or_else(|| {
            StreamOpsError::Failed(format!(
                "clean rollback archive is missing changed bytes for {path}"
            ))
        })
}

fn collect_cleanable_dirs(
    context: &WorkspaceContext,
    absolute_dir: &Path,
    rel_dir: &str,
    include_ignored: bool,
    planned_files: &BTreeSet<String>,
    protected_roots: &[String],
    planned_dirs: &mut BTreeSet<String>,
) -> Result<bool, StreamOpsError> {
    // Nested Git repositories and worktrees own their own .git entry and must
    // not be entered or pruned by sd clean.
    if !rel_dir.is_empty() && fs::symlink_metadata(absolute_dir.join(".git")).is_ok() {
        return Ok(false);
    }
    let mut all_children_removed = true;
    for entry in fs::read_dir(absolute_dir).map_err(|error| {
        let label = if rel_dir.is_empty() { "." } else { rel_dir };
        StreamOpsError::Failed(format!(
            "could not enumerate clean directory {label}: {error}"
        ))
    })? {
        let entry = entry.map_err(|error| StreamOpsError::Failed(error.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err(StreamOpsError::Failed(format!(
                "clean encountered non-UTF-8 entry under {}",
                absolute_dir.display()
            )));
        };
        let child_rel = if rel_dir.is_empty() {
            name
        } else {
            format!("{rel_dir}/{name}")
        };
        if protected_path(&child_rel, protected_roots) {
            all_children_removed = false;
            continue;
        }
        let child_abs = entry.path();
        let metadata = fs::symlink_metadata(&child_abs).map_err(|error| {
            StreamOpsError::Failed(format!("could not inspect clean path {child_rel}: {error}"))
        })?;
        if metadata.file_type().is_symlink() {
            all_children_removed = false;
            continue;
        }
        if metadata.is_dir() {
            if !include_ignored {
                let ignored = context
                    .repository
                    .is_path_ignored(&child_rel)
                    .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
                if ignored {
                    all_children_removed = false;
                    continue;
                }
            }
            let child_emptied = collect_cleanable_dirs(
                context,
                &child_abs,
                &child_rel,
                include_ignored,
                planned_files,
                protected_roots,
                planned_dirs,
            )?;
            if child_emptied {
                planned_dirs.insert(child_rel);
            } else {
                all_children_removed = false;
            }
        } else if !planned_files.contains(&child_rel) {
            all_children_removed = false;
        }
    }
    Ok(all_children_removed)
}

fn remove_planned_directories(
    repo_root: &Path,
    planned_dirs: &[String],
) -> Result<Vec<String>, StreamOpsError> {
    let mut ordered = planned_dirs.to_vec();
    ordered.sort_by(|left, right| {
        let left_depth = left.split('/').count();
        let right_depth = right.split('/').count();
        right_depth.cmp(&left_depth).then_with(|| left.cmp(right))
    });
    let mut removed = Vec::new();
    for dir in ordered {
        let absolute = repo_root.join(&dir);
        match fs::remove_dir(&absolute) {
            Ok(()) => removed.push(dir),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(StreamOpsError::Failed(format!(
                    "could not remove empty directory {dir}: {error}"
                )));
            }
        }
    }
    removed.sort();
    Ok(removed)
}

fn guard_sidequest_switch(args: &[String], requested_root: &Path) -> Result<(), StreamOpsError> {
    let Some(verb) = args.first().map(String::as_str) else {
        return Ok(());
    };
    if verb != "switch" && verb != "create" {
        return Ok(());
    }
    let Some(target) = args.get(1) else {
        return Ok(());
    };
    let timestamp = timestamp_now()?;
    let context = cli_workspace(requested_root, timestamp)
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?;
    let (state, _) = load_streams(&context, "0")?;
    let current = current_stream(&state, &context)?;
    let Some(profile) = context
        .profile_dir
        .as_ref()
        .map_err(|error| StreamOpsError::Failed(error.to_string()))?
    else {
        return Ok(());
    };
    let path = profile.join("sidequests.json");
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(StreamOpsError::Failed(error.to_string())),
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        StreamOpsError::Failed(format!("could not parse sidequest registry: {error}"))
    })?;
    let Some(entries) = value.get("sidequests").and_then(Value::as_object) else {
        return Ok(());
    };
    let common_git_dir = &context.repository.info().common_git_dir;
    let repo_root = match common_git_dir.parent() {
        Some(path) => path,
        None => context.repo_root.as_path(),
    }
    .to_string_lossy()
    .to_string();
    for entry in entries.values() {
        let same_worktree =
            entry.get("wtName").and_then(Value::as_str) == Some(context.worktree.as_str());
        let same_repo = entry.get("repoRoot").and_then(Value::as_str) == Some(repo_root.as_str());
        let active = matches!(
            entry.get("state").and_then(Value::as_str),
            Some("active" | "published")
        );
        let attached = entry.get("stream").and_then(Value::as_str) == Some(current);
        if same_worktree && same_repo && active && attached && target != current {
            return Err(StreamOpsError::Failed(format!(
                "cannot switch away from stream {current} while an active sidequest is attached"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{run, run_stream, StreamOpsError};
    use crate::dpk::{self, DpkAction, DpkFileType};
    use crate::git_engine::GitRepository;
    use crate::sidecar::PendingState;
    use crate::test_support::Required;
    use git2::{Oid, Repository, Signature};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestRepository {
        path: PathBuf,
    }

    impl TestRepository {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("test clock is before Unix epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!("soda-stream-ops-{name}-{unique}"));
            fs::create_dir_all(&path).required("create stream operations test repository");
            let repository =
                Repository::init(&path).required("initialize stream operations repository");
            fs::write(path.join(".git").join("info").join("exclude"), b".sd/\n")
                .required("ignore stream operations workspace");
            let mut config = repository
                .config()
                .required("read stream operations repository config");
            config
                .set_str("user.name", "Soda Stream Operations Test")
                .required("configure stream operations user name");
            config
                .set_str("user.email", "stream-ops@example.invalid")
                .required("configure stream operations user email");
            let fixture = Self { path };
            fixture.commit_file(b"base\n");
            fixture
        }

        fn commit_file(&self, contents: &[u8]) -> git2::Oid {
            self.commit_path("file.txt", contents)
        }

        fn commit_path(&self, path: &str, contents: &[u8]) -> git2::Oid {
            let repository =
                Repository::open(&self.path).required("open stream operations test repository");
            fs::write(self.path.join(path), contents)
                .required("write stream operations commit file");
            let mut index = repository
                .index()
                .required("read stream operations test index");
            index
                .add_path(Path::new(path))
                .required("stage stream operations commit file");
            let tree_id = index
                .write_tree()
                .required("write stream operations commit tree");
            index
                .write()
                .required("persist stream operations test index");
            let tree = repository
                .find_tree(tree_id)
                .required("find stream operations commit tree");
            let signature =
                Signature::now("Soda Stream Operations Test", "stream-ops@example.invalid")
                    .required("create stream operations test signature");
            let parents = match repository.head() {
                Ok(head) => vec![head
                    .peel_to_commit()
                    .required("read stream operations parent commit")],
                Err(_) => Vec::new(),
            };
            let parent_refs = parents.iter().collect::<Vec<_>>();
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "stream operations test commit",
                    &tree,
                    &parent_refs,
                )
                .required("create stream operations test commit")
        }

        fn delete_path(&self, path: &str) -> git2::Oid {
            let repository =
                Repository::open(&self.path).required("open stream operations test repository");
            fs::remove_file(self.path.join(path)).required("remove stream operations commit file");
            let mut index = repository
                .index()
                .required("read stream operations test index");
            index
                .remove_path(Path::new(path))
                .required("stage stream operations file deletion");
            let tree_id = index
                .write_tree()
                .required("write stream operations deletion tree");
            index
                .write()
                .required("persist stream operations deletion index");
            let tree = repository
                .find_tree(tree_id)
                .required("find stream operations deletion tree");
            let signature =
                Signature::now("Soda Stream Operations Test", "stream-ops@example.invalid")
                    .required("create stream operations deletion signature");
            let parent = repository
                .head()
                .required("read stream operations deletion parent")
                .peel_to_commit()
                .required("read stream operations deletion parent commit");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "stream operations deletion commit",
                    &tree,
                    &[&parent],
                )
                .required("create stream operations deletion commit")
        }

        fn head(&self) -> git2::Oid {
            Repository::open(&self.path)
                .required("open stream operations head repository")
                .head()
                .required("read stream operations HEAD")
                .target()
                .required("read stream operations HEAD target")
        }

        fn stream(&self, args: &[String]) -> Result<Value, StreamOpsError> {
            run_stream(args, &self.path)
        }

        fn operation(&self, command: &str, args: &[String]) -> Result<Value, StreamOpsError> {
            run(command, args, &self.path)
        }

        fn state(&self) -> Value {
            let contents = fs::read_to_string(self.path.join(".sd").join("streams.json"))
                .required("read stream operations state");
            serde_json::from_str(&contents).required("parse stream operations state")
        }

        fn set_profile_dir(&self) -> PathBuf {
            let profile = self.path.join("test-profile");
            fs::create_dir_all(&profile).required("create stream operations profile");
            fs::write(
                self.path.join(".sd").join("config.json"),
                serde_json::to_vec(&json!({ "profileDir": profile }))
                    .required("serialize profile config"),
            )
            .required("write stream operations profile config");
            profile
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn normalize_line_endings(bytes: &[u8]) -> Vec<u8> {
        let mut normalized = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                normalized.push(b'\n');
                index += 2;
            } else {
                normalized.push(bytes[index]);
                index += 1;
            }
        }
        normalized
    }

    #[test]
    fn commit_block_allows_compact_preview_but_refuses_forced_execution(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = TestRepository::new("compact-policy");
        let base = fixture.head();
        let old_tip = fixture.commit_file(b"compact policy content\n");
        crate::workspace_init::initialize(&fixture.path, "compact-policy")?;
        crate::config::run_cli(&fixture.path, &strings(&["set", "commit.blocked", "true"]))
            .required("enable compact commit policy");
        let preview = fixture.stream(&strings(&["compact", "-n", "-b", &base.to_string()]))?;
        assert_eq!(preview["dryRun"], true);
        assert_eq!(preview["oldTip"], old_tip.to_string());
        let repository = Repository::open(&fixture.path)?;
        let index = fs::read(repository.path().join("index"))?;
        let contents = fs::read(fixture.path.join("file.txt"))?;
        let refusal = match fixture.stream(&strings(&["compact", "-f", "-b", &base.to_string()])) {
            Err(error) => error,
            Ok(value) => panic!("blocked compact succeeded: {value}"),
        };
        assert!(refusal.to_string().contains("commit.blocked=true"));
        assert_eq!(fixture.head(), old_tip);
        assert_eq!(fs::read(repository.path().join("index"))?, index);
        assert_eq!(fs::read(fixture.path.join("file.txt"))?, contents);
        crate::config::run_cli(&fixture.path, &strings(&["set", "commit.blocked", "false"]))
            .required("disable compact commit policy");
        let compacted = fixture.stream(&strings(&["compact", "-f", "-b", &base.to_string()]))?;
        assert_eq!(compacted["dryRun"], false);
        assert_eq!(compacted["oldTip"], old_tip.to_string());
        assert_eq!(compacted["newTip"], fixture.head().to_string());
        Ok(())
    }

    #[test]
    fn compact_preview_reports_threshold_hits_and_force_preserves_old_tip() {
        let fixture = TestRepository::new("compact");
        let base = fixture.head();
        let old_tip = fixture.commit_file(b"large enough blob\n");

        let preview_args = vec![
            "compact".to_owned(),
            "-n".to_owned(),
            "-b".to_owned(),
            base.to_string(),
            "-t".to_owned(),
            "4".to_owned(),
        ];
        let preview = fixture
            .stream(&preview_args)
            .required("compact preview should succeed");
        assert_eq!(preview["dryRun"], true);
        assert_eq!(preview["base"], base.to_string());
        assert_eq!(preview["oldTip"], old_tip.to_string());
        assert_eq!(preview["droppedCommits"], 1);
        let oversized = preview["oversizedObjects"]
            .as_array()
            .required("compact preview oversized object list");
        let file_object = oversized
            .iter()
            .find(|object| object["path"] == "file.txt")
            .required("compact preview file object");
        assert!(
            file_object["bytes"]
                .as_u64()
                .required("compact object size")
                >= 4
        );
        assert_eq!(file_object["severity"], "warn");
        assert_eq!(fixture.head(), old_tip);

        let refusal = match fixture.stream(&strings(&["compact", "-b", &base.to_string()])) {
            Err(error) => error,
            Ok(value) => panic!("compact without reason or force succeeded: {value}"),
        };
        assert!(matches!(refusal, StreamOpsError::Invalid(_)));
        assert_eq!(fixture.head(), old_tip);

        let forced = fixture
            .stream(&strings(&[
                "compact",
                "-f",
                "-b",
                &base.to_string(),
                "-t",
                "4",
            ]))
            .required("forced compact should succeed");
        let new_tip = Oid::from_str(forced["newTip"].as_str().required("forced compact new tip"))
            .required("parse forced compact new tip");
        let recovery_ref = forced["recoveryRef"]
            .as_str()
            .required("forced compact recovery ref");
        let recovery_path = PathBuf::from(
            forced["recoveryPath"]
                .as_str()
                .required("forced compact recovery path"),
        );
        assert_eq!(forced["dryRun"], false);
        assert_eq!(forced["reason"], "forced stream compact");
        assert_ne!(new_tip, old_tip);
        assert_eq!(fixture.head(), new_tip);
        assert_eq!(
            Repository::open(&fixture.path)
                .required("open compact recovery repository")
                .find_reference(recovery_ref)
                .required("read compact recovery ref")
                .target(),
            Some(old_tip)
        );
        assert!(recovery_path.is_file());
        let recovery: Value = serde_json::from_str(
            &fs::read_to_string(recovery_path).required("read compact recovery sidecar"),
        )
        .required("parse compact recovery sidecar");
        assert_eq!(recovery["oldTip"], old_tip.to_string());
    }

    #[test]
    fn rewind_updates_head_bytes_and_pending_state_without_moving_ref() {
        let fixture = TestRepository::new("rewind");
        let base = fixture.head();
        let tip = fixture.commit_file(b"tip\n");

        let rewind = fixture
            .operation("rewind", &[format!("file.txt@{base}")])
            .required("rewind should succeed");
        assert_eq!(rewind[0]["status"], "rewound");
        assert_eq!(rewind[0]["path"], "file.txt");
        assert_eq!(rewind[0]["rev"], base.to_string());
        assert_eq!(
            normalize_line_endings(
                &fs::read(fixture.path.join("file.txt")).required("read rewound file"),
            ),
            b"base\n"
        );
        assert_eq!(fixture.head(), tip);

        let pending_path = fixture
            .path
            .join(".sd")
            .join("worktrees")
            .join("main")
            .join("pending.json");
        let pending: PendingState = serde_json::from_str(
            &fs::read_to_string(&pending_path).required("read rewind pending state"),
        )
        .required("parse rewind pending state");
        let default_files = &pending.changelists["default"].files;
        assert_eq!(default_files.len(), 1);
        assert_eq!(default_files[0].workspace_path, "file.txt");
        assert_eq!(default_files[0].action, "edit");

        let refusal = match fixture.operation("rewind", &strings(&["file.txt"])) {
            Err(error) => error,
            Ok(value) => panic!("opened file rewind succeeded without force: {value}"),
        };
        assert!(refusal.to_string().contains("opened file"));
        assert_eq!(
            normalize_line_endings(
                &fs::read(fixture.path.join("file.txt")).required("read refused rewind file"),
            ),
            b"base\n"
        );
        assert_eq!(fixture.head(), tip);

        let forced = fixture
            .operation("rewind", &strings(&["-f", "file.txt"]))
            .required("forced rewind should succeed");
        assert_eq!(forced[0]["status"], "rewound");
        assert_eq!(
            normalize_line_endings(
                &fs::read(fixture.path.join("file.txt")).required("read forced rewind file"),
            ),
            b"tip\n"
        );
        let pending: PendingState = serde_json::from_str(
            &fs::read_to_string(&pending_path).required("read forced rewind pending state"),
        )
        .required("parse forced rewind pending state");
        assert_eq!(pending.changelists["default"].files.len(), 1);
        assert_eq!(fixture.head(), tip);
    }

    #[test]
    fn rewind_reads_target_tree_and_preserves_binary_pending_type() {
        let fixture = TestRepository::new("rewind-target-tree");
        let current = fixture.commit_path("payload.bin", &[0, 255, 1, 2]);
        fs::write(fixture.path.join("payload.bin"), [3_u8, 4, 5])
            .required("write binary rewind worktree bytes");

        let rewind = fixture
            .operation("rewind", &[format!("payload.bin@{current}")])
            .required("binary rewind should succeed");
        assert_eq!(rewind[0]["status"], "rewound");
        assert_eq!(
            fs::read(fixture.path.join("payload.bin")).required("read rewound binary file"),
            [0_u8, 255, 1, 2]
        );

        let pending_path = fixture
            .path
            .join(".sd")
            .join("worktrees")
            .join("main")
            .join("pending.json");
        let pending: PendingState = serde_json::from_str(
            &fs::read_to_string(&pending_path).required("read binary rewind pending state"),
        )
        .required("parse binary rewind pending state");
        let file = &pending.changelists["default"].files[0];
        assert_eq!(file.action, "edit");
        assert_eq!(file.file_type, "binary");
    }

    #[test]
    fn rewind_matches_paths_from_the_target_tree_when_current_head_deleted_them() {
        let fixture = TestRepository::new("rewind-target-add");
        let base = fixture.head();
        let deleted = fixture.delete_path("file.txt");
        assert_ne!(base, deleted);
        assert!(!fixture.path.join("file.txt").exists());

        let rewind = fixture
            .operation("rewind", &[format!("file.txt@{base}")])
            .required("rewind should restore target-only path");
        assert_eq!(rewind[0]["status"], "rewound");
        assert_eq!(
            normalize_line_endings(
                &fs::read(fixture.path.join("file.txt")).required("read restored target-only file"),
            ),
            b"base\n"
        );

        let pending_path = fixture
            .path
            .join(".sd")
            .join("worktrees")
            .join("main")
            .join("pending.json");
        let pending: PendingState = serde_json::from_str(
            &fs::read_to_string(&pending_path).required("read target-only rewind pending state"),
        )
        .required("parse target-only rewind pending state");
        let file = &pending.changelists["default"].files[0];
        assert_eq!(file.action, "add");
        assert_eq!(file.file_type, "text");
        assert_eq!(fixture.head(), deleted);
    }

    #[test]
    fn rewind_rollback_restores_a_previously_missing_tracked_file() {
        let fixture = TestRepository::new("rewind-rollback-missing");
        let head = fixture.commit_file(b"tip\n");
        let context = crate::workspace_init::cli_workspace(&fixture.path, "rollback")
            .required("initialize rewind rollback workspace");
        fs::remove_file(fixture.path.join("file.txt")).required("remove original tracked file");
        context
            .repository
            .checkout_path_at(head, Path::new("file.txt"))
            .required("apply rewind target before rollback");

        let mut original = BTreeMap::new();
        original.insert("file.txt".to_owned(), None);
        super::rollback_rewind(&context, head, &["file.txt".to_owned()], &original)
            .required("rollback should restore original absence");

        assert!(!fixture.path.join("file.txt").exists());
    }

    #[test]
    fn clean_preview_lists_files_and_archives_bytes_before_deletion() {
        let fixture = TestRepository::new("clean");
        let _ = fixture
            .stream(&strings(&["list"]))
            .required("initialize clean workspace");
        let profile = fixture.set_profile_dir();
        fs::create_dir_all(profile.join("clean-recovery"))
            .required("create clean recovery directory");
        fs::create_dir_all(fixture.path.join("nested")).required("create clean nested directory");
        fs::write(fixture.path.join("scratch.txt"), b"scratch\n")
            .required("write clean scratch file");
        fs::write(
            fixture.path.join("nested").join("data.bin"),
            [0_u8, 0xff, 1, 2, 3],
        )
        .required("write clean binary file");

        let preview = fixture
            .operation("clean", &strings(&["-n"]))
            .required("clean preview should succeed");
        assert_eq!(preview["dryRun"], true);
        let planned = preview["planned"]
            .as_array()
            .required("clean preview planned files");
        assert_eq!(preview["count"].as_u64(), Some(planned.len() as u64));
        assert!(planned.iter().any(|path| path == "scratch.txt"));
        assert!(planned.iter().any(|path| path == "nested/data.bin"));
        assert_eq!(preview["plannedDirs"], json!(["nested"]));
        assert_eq!(preview["removedDirs"], json!([]));
        let preview_recovery = PathBuf::from(
            preview["recovery"]
                .as_str()
                .required("preview recovery path"),
        );
        assert_eq!(
            preview_recovery.parent(),
            Some(profile.join("clean-recovery").as_path())
        );
        let preview_name = preview_recovery
            .file_name()
            .and_then(|name| name.to_str())
            .required("preview recovery file name");
        assert!(preview_name.starts_with("clean-main-"));
        assert!(preview_name.ends_with(".dpk"));
        assert!(!preview_recovery.exists());
        assert!(fixture.path.join("scratch.txt").is_file());
        assert!(fixture.path.join("nested").join("data.bin").is_file());

        let cleaned = fixture
            .operation("clean", &[])
            .required("clean should archive and remove files");
        assert_eq!(cleaned["dryRun"], false);
        assert_eq!(cleaned["count"], 2);
        let removed = cleaned["removed"]
            .as_array()
            .required("clean removed files");
        assert!(removed.iter().any(|path| path == "scratch.txt"));
        assert!(removed.iter().any(|path| path == "nested/data.bin"));
        assert_eq!(cleaned["plannedDirs"], json!(["nested"]));
        assert_eq!(cleaned["removedDirs"], json!(["nested"]));
        assert!(!fixture.path.join("scratch.txt").exists());
        assert!(!fixture.path.join("nested").exists());

        let recovery_path =
            PathBuf::from(cleaned["recovery"].as_str().required("clean recovery path"));
        assert!(recovery_path.is_file());
        let archive = dpk::read_archive(&recovery_path).required("read clean recovery archive");
        assert_eq!(archive.manifest.records.len(), 2);
        let scratch = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "scratch.txt")
            .required("find archived scratch file");
        assert_eq!(scratch.action, DpkAction::Add);
        assert_eq!(scratch.base_rev, 0);
        assert_eq!(scratch.changed.as_deref(), Some(b"scratch\n".as_slice()));
        let binary = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "nested/data.bin")
            .required("find archived binary file");
        assert_eq!(binary.action, DpkAction::Add);
        assert_eq!(binary.file_type, DpkFileType::Binary);
        assert_eq!(binary.base_rev, 0);
        assert_eq!(
            binary.changed.as_deref(),
            Some([0_u8, 0xff, 1, 2, 3].as_slice())
        );
    }

    #[test]
    fn clean_empty_plan_has_no_recovery_artifact() {
        let fixture = TestRepository::new("clean-empty");
        let _ = fixture
            .stream(&strings(&["list"]))
            .required("initialize empty clean workspace");
        let profile = fixture.set_profile_dir();

        let cleaned = fixture
            .operation("clean", &[])
            .required("empty clean should succeed");

        assert_eq!(cleaned["dryRun"], false);
        assert_eq!(cleaned["planned"], json!([]));
        assert_eq!(cleaned["plannedDirs"], json!([]));
        assert_eq!(cleaned["removed"], json!([]));
        assert_eq!(cleaned["removedDirs"], json!([]));
        assert_eq!(cleaned["count"], 0);
        assert!(cleaned["recovery"].is_null());
        assert!(!profile.join("clean-recovery").exists());
    }

    #[test]
    fn clean_removes_standalone_and_nested_empty_directories_and_reports_them() {
        let fixture = TestRepository::new("clean-empty-dirs");
        let _ = fixture
            .stream(&strings(&["list"]))
            .required("initialize clean empty dirs workspace");
        let _profile = fixture.set_profile_dir();
        fs::create_dir_all(fixture.path.join("tracked")).required("create tracked dir");
        fixture.commit_path("tracked/keep.txt", b"keep\n");
        fs::create_dir_all(fixture.path.join("empty_top")).required("create empty top dir");
        fs::create_dir_all(fixture.path.join("deep/mid/leaf")).required("create nested empty dirs");
        fs::create_dir_all(fixture.path.join("tracked/empty_child"))
            .required("create tracked empty child dir");
        fs::create_dir_all(fixture.path.join("mixed/sub")).required("create mixed sub dir");
        fs::create_dir_all(fixture.path.join("mixed/empty_sibling"))
            .required("create mixed empty sibling dir");
        fs::write(fixture.path.join("mixed/sub/temp.txt"), b"temp\n")
            .required("write mixed untracked file");

        let expected_dirs = json!([
            "deep",
            "deep/mid",
            "deep/mid/leaf",
            "empty_top",
            "mixed",
            "mixed/empty_sibling",
            "mixed/sub",
            "tracked/empty_child"
        ]);

        let preview = fixture
            .operation("clean", &strings(&["-n"]))
            .required("clean preview should succeed");
        assert_eq!(preview["dryRun"], true);
        assert_eq!(preview["planned"], json!(["mixed/sub/temp.txt"]));
        assert_eq!(preview["plannedDirs"], expected_dirs);
        assert_eq!(preview["removed"], json!([]));
        assert_eq!(preview["removedDirs"], json!([]));
        assert_eq!(preview["count"], 1);
        assert!(preview["recovery"].is_string());
        assert!(fixture.path.join("deep/mid/leaf").is_dir());
        assert!(fixture.path.join("mixed/sub/temp.txt").is_file());

        let cleaned = fixture
            .operation("clean", &[])
            .required("clean should remove files and empty dirs");
        assert_eq!(cleaned["dryRun"], false);
        assert_eq!(cleaned["planned"], json!(["mixed/sub/temp.txt"]));
        assert_eq!(cleaned["plannedDirs"], expected_dirs);
        assert_eq!(cleaned["removed"], json!(["mixed/sub/temp.txt"]));
        assert_eq!(cleaned["removedDirs"], expected_dirs);
        assert_eq!(cleaned["count"], 1);
        assert!(cleaned["recovery"].is_string());

        assert!(!fixture.path.join("empty_top").exists());
        assert!(!fixture.path.join("deep").exists());
        assert!(!fixture.path.join("mixed").exists());
        assert!(!fixture.path.join("tracked/empty_child").exists());
        assert!(fixture.path.join("tracked/keep.txt").is_file());
    }

    #[test]
    fn clean_empty_dirs_only_removes_them_without_writing_recovery_archive() {
        let fixture = TestRepository::new("clean-dirs-only");
        let _ = fixture
            .stream(&strings(&["list"]))
            .required("initialize dirs-only clean workspace");
        let profile = fixture.set_profile_dir();
        fs::create_dir_all(fixture.path.join("a/b/c")).required("create nested empty dirs");

        let expected_dirs = json!(["a", "a/b", "a/b/c"]);
        let preview = fixture
            .operation("clean", &strings(&["-n"]))
            .required("dirs-only preview should succeed");
        assert_eq!(preview["dryRun"], true);
        assert_eq!(preview["planned"], json!([]));
        assert_eq!(preview["plannedDirs"], expected_dirs);
        assert_eq!(preview["removed"], json!([]));
        assert_eq!(preview["removedDirs"], json!([]));
        assert_eq!(preview["count"], 0);
        assert!(preview["recovery"].is_null());
        assert!(fixture.path.join("a/b/c").is_dir());

        let cleaned = fixture
            .operation("clean", &[])
            .required("dirs-only clean should remove empty dirs");
        assert_eq!(cleaned["dryRun"], false);
        assert_eq!(cleaned["planned"], json!([]));
        assert_eq!(cleaned["plannedDirs"], expected_dirs);
        assert_eq!(cleaned["removed"], json!([]));
        assert_eq!(cleaned["removedDirs"], expected_dirs);
        assert_eq!(cleaned["count"], 0);
        assert!(cleaned["recovery"].is_null());
        assert!(!profile.join("clean-recovery").exists());
        assert!(!fixture.path.join("a").exists());
    }

    #[test]
    fn clean_preserves_gitignored_empty_directories_unless_include_ignored() {
        let fixture = TestRepository::new("clean-ignored-dirs");
        let _ = fixture
            .stream(&strings(&["list"]))
            .required("initialize ignored dirs clean workspace");
        let _profile = fixture.set_profile_dir();
        fixture.commit_path(
            ".gitignore",
            b"ignored_slash/\nignored_plain\n*.ignored_dir/\nparent/ignored_child/\n*.log\n",
        );

        fs::create_dir_all(fixture.path.join("ignored_slash/nested_empty"))
            .required("create ignored slash dir");
        fs::create_dir_all(fixture.path.join("ignored_plain")).required("create ignored plain dir");
        fs::create_dir_all(fixture.path.join("foo.ignored_dir"))
            .required("create wildcard ignored dir");
        fs::create_dir_all(fixture.path.join("parent/ignored_child"))
            .required("create nested ignored child dir");
        fs::create_dir_all(fixture.path.join("parent/unignored_empty"))
            .required("create unignored empty child dir");
        fs::create_dir_all(fixture.path.join("logs/empty_sub"))
            .required("create logs empty subdir");
        fs::write(fixture.path.join("logs/app.log"), b"ignored log\n")
            .required("write ignored log file");
        fs::create_dir_all(fixture.path.join("not_ignored_empty"))
            .required("create unignored empty dir");

        let cleaned = fixture
            .operation("clean", &[])
            .required("default clean should preserve ignored paths");
        assert_eq!(cleaned["includeIgnored"], false);
        assert_eq!(cleaned["removed"], json!([]));
        assert_eq!(
            cleaned["removedDirs"],
            json!([
                "logs/empty_sub",
                "not_ignored_empty",
                "parent/unignored_empty"
            ])
        );
        assert!(fixture.path.join("ignored_slash/nested_empty").is_dir());
        assert!(fixture.path.join("ignored_plain").is_dir());
        assert!(fixture.path.join("foo.ignored_dir").is_dir());
        assert!(fixture.path.join("parent/ignored_child").is_dir());
        assert!(fixture.path.join("logs/app.log").is_file());
        assert!(!fixture.path.join("not_ignored_empty").exists());
        assert!(!fixture.path.join("parent/unignored_empty").exists());
        assert!(!fixture.path.join("logs/empty_sub").exists());

        let cleaned_all = fixture
            .operation("clean", &strings(&["-x"]))
            .required("clean -x should remove ignored files and dirs");
        assert_eq!(cleaned_all["includeIgnored"], true);
        assert_eq!(cleaned_all["removed"], json!(["logs/app.log"]));
        assert_eq!(
            cleaned_all["removedDirs"],
            json!([
                "foo.ignored_dir",
                "ignored_plain",
                "ignored_slash",
                "ignored_slash/nested_empty",
                "logs",
                "parent",
                "parent/ignored_child"
            ])
        );
        assert!(!fixture.path.join("ignored_slash").exists());
        assert!(!fixture.path.join("ignored_plain").exists());
        assert!(!fixture.path.join("foo.ignored_dir").exists());
        assert!(!fixture.path.join("parent").exists());
        assert!(!fixture.path.join("logs").exists());
        assert!(fixture.path.join(".git").is_dir());
        assert!(fixture.path.join(".sd").is_dir());
    }

    #[test]
    fn clean_skips_protected_roots_and_nested_git_directories() {
        let fixture = TestRepository::new("clean-protected-dirs");
        let _ = fixture
            .stream(&strings(&["list"]))
            .required("initialize protected dirs clean workspace");
        let in_repo_profile = fixture.path.join("soda-profile");
        fs::create_dir_all(in_repo_profile.join("empty_inside_profile"))
            .required("create in-repo profile dir");
        fs::write(
            fixture.path.join(".sd").join("config.json"),
            json!({ "profileDir": in_repo_profile }).to_string(),
        )
        .required("configure in-repo profile dir");
        fs::create_dir_all(fixture.path.join("nested_repo/.git/branches"))
            .required("create nested git directory");
        fs::create_dir_all(fixture.path.join("nested_repo/empty_sub"))
            .required("create empty dir inside nested git repo");
        fs::create_dir_all(fixture.path.join("removable_empty"))
            .required("create removable empty dir");

        let cleaned = fixture
            .operation("clean", &[])
            .required("clean should skip protected and nested git dirs");
        assert_eq!(cleaned["removedDirs"], json!(["removable_empty"]));
        assert!(in_repo_profile.join("empty_inside_profile").is_dir());
        assert!(fixture.path.join("nested_repo/.git/branches").is_dir());
        assert!(fixture.path.join("nested_repo/empty_sub").is_dir());
        assert!(fixture.path.join(".git").is_dir());
        assert!(fixture.path.join(".sd").is_dir());
        assert!(!fixture.path.join("removable_empty").exists());
    }

    #[test]
    fn repository_default_metadata_covers_attached_and_detached_bindings() {
        let fixture = TestRepository::new("bindings");
        let repository = Repository::open(&fixture.path).required("open binding repository");
        repository
            .config()
            .required("read binding repository config")
            .set_str("init.defaultBranch", "main")
            .required("set binding repository default branch");
        let remote_fixture = TestRepository {
            path: fixture.path.with_extension("remote"),
        };
        let remote = Repository::clone(
            fixture.path.to_str().required("binding fixture path"),
            &remote_fixture.path,
        )
        .required("clone binding remote");
        remote
            .reference("refs/heads/topic", fixture.head(), false, "binding fixture")
            .required("create remote topic branch");
        for name in ["origin", "upstream"] {
            repository
                .remote(
                    name,
                    remote_fixture.path.to_str().required("binding remote path"),
                )
                .required("configure binding remote");
        }

        let bound = fixture
            .stream(&strings(&["bind", "origin/topic"]))
            .required("bind attached default stream");
        assert_eq!(bound[0]["name"], "default");
        assert_eq!(bound[0]["remote"], "origin");
        assert_eq!(bound[0]["remoteBranch"], "topic");
        assert!(GitRepository::discover(&fixture.path)
            .required("discover attached binding repository")
            .info()
            .head_name
            .is_some());

        let unbound = fixture
            .stream(&strings(&["unbind"]))
            .required("unbind attached default stream");
        assert_eq!(unbound[0]["remoteBranch"], "main");
        let state = fixture.state();
        assert_eq!(state["defaultBranch"], "main");
        assert_eq!(state["streams"]["default"]["remoteBranch"], "main");

        fixture
            .stream(&strings(&["create", "feature"]))
            .required("create detached binding stream");
        assert!(Repository::open(&fixture.path)
            .required("discover detached binding repository")
            .head_detached()
            .required("read detached binding HEAD"));
        fixture
            .stream(&strings(&["bind", "upstream/topic"]))
            .required("bind detached named stream");
        let state = fixture.state();
        assert_eq!(state["current"]["main"], "feature");
        assert_eq!(state["streams"]["feature"]["remote"], "upstream");
        assert_eq!(state["streams"]["feature"]["remoteBranch"], "topic");
        assert!(Repository::open(&fixture.path)
            .required("open detached binding repository")
            .find_reference("refs/sd/streams/feature")
            .is_ok());
    }

    #[test]
    fn invalid_stream_input_fails_before_workspace_state_is_created() {
        let fixture = TestRepository::new("invalid");
        let error = match fixture.stream(&strings(&["bind", "origin"])) {
            Err(error) => error,
            Ok(value) => panic!("invalid bind target succeeded: {value}"),
        };
        assert!(matches!(error, StreamOpsError::Invalid(_)));
        assert!(error.to_string().contains("<remote>/<branch>"));

        let listed = fixture
            .stream(&strings(&["list"]))
            .required("valid list should still initialize stream state");
        assert_eq!(listed, json!([{ "name": "default", "current": true }]));
        assert!(fixture.path.join(".sd").join("streams.json").is_file());
    }

    #[test]
    fn active_sidequest_refuses_detached_stream_switch_before_head_mutation() {
        let fixture = TestRepository::new("sidequest");
        fixture
            .stream(&strings(&["create", "feature"]))
            .required("create sidequest stream");
        let feature_tip = fixture.head();
        let profile = fixture.set_profile_dir();
        let context = crate::workspace_init::cli_workspace(
            &fixture.path,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("test clock is before Unix epoch")
                .as_millis()
                .to_string(),
        )
        .required("read initialized sidequest workspace");
        let worktree = context.worktree;
        let repository_info = context.repository.info();
        let repo_root = match repository_info.common_git_dir.parent() {
            Some(path) => path,
            None => context.repo_root.as_path(),
        }
        .to_string_lossy()
        .into_owned();
        fs::write(
            profile.join("sidequests.json"),
            serde_json::to_vec(&json!({
                "sidequests": {
                    "sq-1": {
                        "wtName": worktree.clone(),
                        "repoRoot": repo_root,
                        "state": "active",
                        "stream": "feature"
                    }
                }
            }))
            .required("serialize sidequest registry"),
        )
        .required("write sidequest registry");

        let error = match fixture.stream(&strings(&["switch", "default"])) {
            Err(error) => error,
            Ok(value) => panic!("attached sidequest switch succeeded: {value}"),
        };
        assert!(error.to_string().contains("active sidequest is attached"));
        let repository =
            GitRepository::discover(&fixture.path).required("discover sidequest repository");
        let repository_info = repository.info();
        let feature_tip_text = feature_tip.to_string();
        assert!(Repository::open(&fixture.path)
            .required("discover sidequest repository")
            .head_detached()
            .required("read sidequest detached HEAD"));
        assert_eq!(
            repository_info.head.as_deref(),
            Some(feature_tip_text.as_str())
        );
        assert_eq!(fixture.state()["current"][worktree.as_str()], "feature");
        let listed = fixture
            .stream(&strings(&["list"]))
            .required("list current sidequest stream");
        assert_eq!(listed[0]["name"], "feature");
        assert_eq!(listed[0]["current"], true);
    }
}
