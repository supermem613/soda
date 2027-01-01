use crate::git_engine::{GitReference, GitRepository, GitRepositoryError};
use crate::sidecar;
use crate::workspace::validate_changelist_name;
use crate::workspace_init::{
    cli_workspace, cli_workspace_from_repository, worktree_name, WorkspaceContext,
};
use crate::workspace_paths::WorkspacePaths;
use git2::Oid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
pub const DEFAULT_STREAM: &str = "default";
pub(crate) const STREAMS_SCHEMA_VERSION: u32 = 4;
const STREAM_REF_PREFIX: &str = "refs/sd/streams/";
#[derive(Debug)]
pub enum StreamError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for StreamError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for StreamError {}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct StreamsState {
    #[serde(rename = "schemaVersion")]
    pub(crate) schema_version: u32,
    pub(crate) streams: BTreeMap<String, StreamEntry>,
    pub(crate) current: BTreeMap<String, String>,
    #[serde(rename = "defaultBranch", skip_serializing_if = "Option::is_none")]
    pub(crate) default_branch: Option<String>,
    #[serde(flatten)]
    pub(crate) extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct StreamEntry {
    #[serde(default)]
    pub(crate) name: String,
    #[serde(rename = "createdAt")]
    pub(crate) created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) remote: Option<String>,
    #[serde(rename = "remoteBranch", skip_serializing_if = "Option::is_none")]
    pub(crate) remote_branch: Option<String>,
    #[serde(flatten)]
    pub(crate) extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamBinding {
    pub name: String,
    pub remote: Option<String>,
    pub remote_branch: Option<String>,
    pub last_pushed_tip: Option<String>,
    pub target_ref: Option<String>,
    pub target_source: Option<String>,
    pub default_branch: Option<String>,
}

pub(crate) struct SubmitTarget {
    pub reference: String,
    pub named_stream: Option<String>,
}

impl StreamsState {
    fn fresh(worktree: &str, branch: Option<String>, timestamp: &str) -> Self {
        let mut streams = BTreeMap::new();
        streams.insert(
            DEFAULT_STREAM.to_owned(),
            StreamEntry {
                name: DEFAULT_STREAM.to_owned(),
                created_at: timestamp.to_owned(),
                tip: None,
                remote: None,
                remote_branch: None,
                extra: BTreeMap::new(),
            },
        );
        let mut current = BTreeMap::new();
        current.insert(worktree.to_owned(), DEFAULT_STREAM.to_owned());
        Self {
            schema_version: STREAMS_SCHEMA_VERSION,
            streams,
            current,
            default_branch: branch,
            extra: BTreeMap::new(),
        }
    }
}

struct LoadedState {
    state: StreamsState,
    path: PathBuf,
    changed: bool,
}
pub(crate) fn read_streams_state_file(path: &Path) -> Result<Option<StreamsState>, String> {
    match fs::read_to_string(path) {
        Ok(contents) => serde_json::from_str(&contents)
            .map(Some)
            .map_err(|error| format!("could not parse stream state {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "could not read stream state {}: {error}",
            path.display()
        )),
    }
}

pub(crate) fn write_streams_state_file(path: &Path, state: &StreamsState) -> Result<(), String> {
    sidecar::write_json_atomic(path, state)
        .map_err(|error| format!("could not write stream state {}: {error}", path.display()))
}

#[derive(Clone, Debug)]
enum HeadLocation {
    Branch(String),
    Detached(Oid),
}

enum Request<'a> {
    List,
    Create(&'a str),
    Switch(&'a str),
    Delete(&'a str),
    Bind(&'a str),
    Unbind,
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, StreamError> {
    let request = parse_request(args)?;
    let timestamp = timestamp_now()?;
    let context = cli_workspace(requested_root, timestamp.clone())
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, &context, &timestamp)?;

    match request {
        Request::List => list_streams(&loaded, &context, &timestamp),
        Request::Create(name) => create_stream(&mut loaded, &context, name, &timestamp),
        Request::Switch(name) => switch_stream(&mut loaded, &context, name, &timestamp, "switched"),
        Request::Delete(name) => delete_stream(&mut loaded, &context, name, &timestamp),
        Request::Bind(target) => bind_stream(&mut loaded, &context, target, &timestamp),
        Request::Unbind => unbind_stream(&mut loaded, &context, &timestamp),
    }
}

fn bind_stream(
    loaded: &mut LoadedState,
    context: &WorkspaceContext,
    target: &str,
    _timestamp: &str,
) -> Result<Value, StreamError> {
    let (remote, remote_branch) = parse_bind_target(target)?;
    let name = current_stream(&loaded.state, &context.worktree)?.to_owned();
    let entry = loaded
        .state
        .streams
        .get_mut(&name)
        .ok_or_else(|| StreamError::Failed(format!("no such current stream {name}")))?;
    if entry.remote.as_deref() != Some(remote)
        || entry.remote_branch.as_deref() != Some(remote_branch)
    {
        entry.extra.remove("lastPushedTip");
    }
    entry.remote = Some(remote.to_owned());
    entry.remote_branch = Some(remote_branch.to_owned());
    if name == DEFAULT_STREAM && loaded.state.default_branch.is_none() {
        loaded.state.default_branch = current_branch(context.repository.info());
    }
    write_state(loaded)?;
    loaded.changed = false;
    Ok(json!([{
        "action": "bound",
        "name": name,
        "remote": remote,
        "remoteBranch": remote_branch,
    }]))
}

fn parse_request(args: &[String]) -> Result<Request<'_>, StreamError> {
    match args {
        [] => Ok(Request::List),
        [verb] if verb == "list" => Ok(Request::List),
        [verb, name] if verb == "create" => {
            validate_name(name)?;
            Ok(Request::Create(name))
        }
        [verb, name] if verb == "switch" => {
            validate_name(name)?;
            Ok(Request::Switch(name))
        }
        [verb, name] if verb == "delete" => {
            validate_name(name)?;
            Ok(Request::Delete(name))
        }
        [verb, target] if verb == "bind" => {
            parse_bind_target(target)?;
            Ok(Request::Bind(target))
        }
        [verb] if verb == "unbind" => Ok(Request::Unbind),
        [verb] if verb == "create" || verb == "switch" || verb == "delete" => {
            Err(StreamError::Invalid(format!("usage: stream {verb} <name>")))
        }
        [verb] if verb == "bind" => Err(StreamError::Invalid(
            "usage: stream bind <remote>/<branch>".to_owned(),
        )),
        [verb] if verb == "list" || verb == "unbind" => {
            Err(StreamError::Invalid("usage: stream".to_owned()))
        }
        [verb, ..] => Err(StreamError::Invalid(format!(
            "unknown 'stream' subcommand '{verb}'"
        ))),
    }
}

fn validate_name(name: &str) -> Result<(), StreamError> {
    validate_changelist_name(name)
        .map_err(|error| StreamError::Invalid(format!("invalid stream name '{name}': {error}")))
}

fn parse_bind_target(target: &str) -> Result<(&str, &str), StreamError> {
    let Some((remote, branch)) = target.split_once('/') else {
        return Err(StreamError::Invalid(
            "bind target must be <remote>/<branch>".to_owned(),
        ));
    };
    if remote.is_empty() || branch.is_empty() {
        return Err(StreamError::Invalid(
            "bind target must be <remote>/<branch>".to_owned(),
        ));
    }
    Ok((remote, branch))
}

fn timestamp_now() -> Result<String, StreamError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .map_err(|_| StreamError::Failed("system clock is before Unix epoch".to_owned()))
}
fn load_state(
    paths: &WorkspacePaths,
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<LoadedState, StreamError> {
    let _sample = crate::perf::sample("stream:load-state");
    let path = paths.streams_path();
    let (mut state, mut changed) = match read_streams_state_file(&path) {
        Ok(Some(state)) => {
            if state.schema_version != STREAMS_SCHEMA_VERSION {
                return Err(StreamError::Failed(format!(
                    "unsupported stream state schema version {} at {}",
                    state.schema_version,
                    path.display()
                )));
            }
            (state, false)
        }
        Ok(None) => {
            let branch = current_branch(context.repository.info());
            (
                StreamsState::fresh(&context.worktree, branch, timestamp),
                true,
            )
        }
        Err(error) => return Err(StreamError::Failed(error)),
    };
    if !state.streams.contains_key(DEFAULT_STREAM) {
        state.streams.insert(
            DEFAULT_STREAM.to_owned(),
            StreamEntry {
                name: DEFAULT_STREAM.to_owned(),
                created_at: timestamp.to_owned(),
                tip: None,
                remote: None,
                remote_branch: None,
                extra: BTreeMap::new(),
            },
        );
        changed = true;
    }
    for (name, entry) in &mut state.streams {
        if entry.name.is_empty() {
            entry.name = name.clone();
            changed = true;
        }
    }
    if !state.current.contains_key(&context.worktree) {
        state
            .current
            .insert(context.worktree.clone(), DEFAULT_STREAM.to_owned());
        changed = true;
    }
    let current = current_stream(&state, &context.worktree)?;
    if current != DEFAULT_STREAM && !state.streams.contains_key(current) {
        return Err(StreamError::Failed(format!(
            "stream state points to missing current stream {current}"
        )));
    }
    if state.default_branch.is_none() {
        if let Some(branch) = current_branch(context.repository.info()) {
            state.default_branch = Some(branch);
            changed = true;
        }
    }
    if let Some(entry) = state.streams.get_mut(DEFAULT_STREAM) {
        if entry.remote.is_none() && entry.remote_branch.is_none() {
            if let Some((remote, branch)) =
                default_remote_binding(&context.repository, state.default_branch.as_deref())
                    .map_err(|error| StreamError::Failed(error.to_string()))?
            {
                entry.remote = Some(remote);
                entry.remote_branch = Some(branch);
                changed = true;
            }
        }
    }
    Ok(LoadedState {
        state,
        path,
        changed,
    })
}

pub(crate) fn default_remote_binding(
    repository: &GitRepository,
    branch: Option<&str>,
) -> Result<Option<(String, String)>, GitRepositoryError> {
    let Some(branch) = branch else {
        return Ok(None);
    };
    let (remote, merge) = repository.local_config_pair(
        &format!("branch.{branch}.remote"),
        &format!("branch.{branch}.merge"),
    )?;
    let Some(remote) = remote.filter(|remote| !remote.is_empty() && remote != ".") else {
        return Ok(None);
    };
    let remote_branch = merge
        .and_then(|reference| reference.strip_prefix("refs/heads/").map(str::to_owned))
        .filter(|branch| !branch.is_empty());
    Ok(remote_branch.map(|branch| (remote, branch)))
}

fn current_stream<'a>(state: &'a StreamsState, worktree: &str) -> Result<&'a str, StreamError> {
    state
        .current
        .get(worktree)
        .map(String::as_str)
        .ok_or_else(|| {
            StreamError::Failed(format!("stream state has no current worktree {worktree}"))
        })
}

pub(crate) fn current_stream_name(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<String, StreamError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let loaded = load_state(&paths, context, timestamp)?;
    current_stream(&loaded.state, &context.worktree).map(str::to_owned)
}

pub fn current_binding(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<StreamBinding, StreamError> {
    read_binding(context, timestamp, true)
}

pub(crate) fn read_binding(
    context: &WorkspaceContext,
    timestamp: &str,
    persist: bool,
) -> Result<StreamBinding, StreamError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let loaded = load_state(&paths, context, timestamp)?;
    if persist && loaded.changed {
        write_state(&loaded)?;
    }
    let name = current_stream(&loaded.state, &context.worktree)?.to_owned();
    let entry = loaded
        .state
        .streams
        .get(&name)
        .ok_or_else(|| StreamError::Failed(format!("no such current stream {name}")))?;
    let last_pushed_tip = entry
        .extra
        .get("lastPushedTip")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let pr = entry.extra.get("pr");
    let target = |key: &str| pr?.get(key)?.as_str().map(str::to_owned);
    Ok(StreamBinding {
        name,
        remote: entry.remote.clone(),
        remote_branch: entry.remote_branch.clone(),
        last_pushed_tip,
        target_ref: target("targetRef"),
        target_source: target("targetSource"),
        default_branch: loaded.state.default_branch.clone(),
    })
}

pub(crate) fn submit_target(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<SubmitTarget, StreamError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let loaded = load_state(&paths, context, timestamp)?;
    let name = current_stream(&loaded.state, &context.worktree)?;
    if name == DEFAULT_STREAM {
        let reference = context
            .repository
            .info()
            .head_name
            .clone()
            .ok_or_else(|| StreamError::Failed("cannot submit on detached HEAD".to_owned()))?;
        return Ok(SubmitTarget {
            reference,
            named_stream: None,
        });
    }
    if context.repository.info().head_name.is_some() {
        return Err(StreamError::Failed(format!(
            "current stream {name} requires detached HEAD"
        )));
    }

    let head = current_head(&context.repository)?;
    let entry = loaded
        .state
        .streams
        .get(name)
        .ok_or_else(|| StreamError::Failed(format!("no such current stream {name}")))?;
    let reference = named_ref(name);
    let target = reference_target(&named_reference(&context.repository, name)?, name)?;
    if target != head {
        return Err(StreamError::Failed(format!(
            "stream {name} reference does not match HEAD"
        )));
    }
    if let Some(tip) = &entry.tip {
        let metadata_tip = Oid::from_str(tip).map_err(|error| {
            StreamError::Failed(format!("stream {name} has an invalid tip: {error}"))
        })?;
        if metadata_tip != target {
            return Err(StreamError::Failed(format!(
                "stream {name} metadata tip does not match its Git reference"
            )));
        }
    }
    Ok(SubmitTarget {
        reference,
        named_stream: Some(name.to_owned()),
    })
}

pub(crate) fn record_submitted_head(
    context: &WorkspaceContext,
    timestamp: &str,
    name: &str,
    old_head: Oid,
    new_head: Oid,
) -> Result<(), StreamError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, context, timestamp)?;
    let current = current_stream(&loaded.state, &context.worktree)?;
    if current != name {
        return Err(StreamError::Failed(format!(
            "current stream changed from {name} before submit completed"
        )));
    }
    if context.repository.info().head_name.is_some() {
        return Err(StreamError::Failed(format!(
            "current stream {name} no longer has detached HEAD"
        )));
    }
    if current_head(&context.repository)? != old_head {
        return Err(StreamError::Failed(format!(
            "HEAD changed before stream {name} submit completed"
        )));
    }
    let reference_target = reference_target(&named_reference(&context.repository, name)?, name)?;
    if reference_target != new_head {
        return Err(StreamError::Failed(format!(
            "stream {name} reference changed before submit state was recorded"
        )));
    }

    let previous_state = loaded.state.clone();
    let entry = loaded
        .state
        .streams
        .get_mut(name)
        .ok_or_else(|| StreamError::Failed(format!("no such stream {name}")))?;
    if let Some(tip) = &entry.tip {
        let metadata_tip = Oid::from_str(tip).map_err(|error| {
            StreamError::Failed(format!("stream {name} has an invalid tip: {error}"))
        })?;
        if metadata_tip != old_head {
            return Err(StreamError::Failed(format!(
                "stream {name} metadata tip changed before submit completed"
            )));
        }
    }

    context
        .repository
        .set_head_detached(new_head)
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    entry.tip = Some(new_head.to_string());
    if let Err(write_error) = write_state(&loaded) {
        let mut rollback_errors = Vec::new();
        if let Err(error) = context.repository.set_head_detached(old_head) {
            rollback_errors.push(format!("restoring HEAD failed: {error}"));
        }
        loaded.state = previous_state;
        if let Err(error) = write_state(&loaded) {
            rollback_errors.push(format!("restoring stream state failed: {error}"));
        }
        let rollback = if rollback_errors.is_empty() {
            String::new()
        } else {
            format!("; {}", rollback_errors.join("; "))
        };
        return Err(StreamError::Failed(format!(
            "could not record submitted tip for stream {name}: {write_error}{rollback}"
        )));
    }
    loaded.changed = false;
    Ok(())
}

/// The current named stream, as unsubmit needs it.
pub(crate) struct UnsubmitStream {
    pub name: String,
    pub reference: String,
    /// The bound remote branch, or the local default branch when the stream has no binding.
    pub upstream: Option<String>,
}

/// Returns `None` when the current stream is not a named stream.
pub(crate) fn unsubmit_stream(
    paths: &WorkspacePaths,
    worktree: &str,
    repository: &GitRepository,
) -> Result<Option<UnsubmitStream>, StreamError> {
    let Some(state) =
        read_streams_state_file(&paths.streams_path()).map_err(StreamError::Failed)?
    else {
        return Ok(None);
    };
    let name = current_stream(&state, worktree)?;
    if name == DEFAULT_STREAM {
        return Ok(None);
    }
    let entry = state
        .streams
        .get(name)
        .ok_or_else(|| StreamError::Failed(format!("no such current stream {name}")))?;
    let head = current_head(repository)?;
    let target = reference_target(&named_reference(repository, name)?, name)?;
    let tip = entry.tip.clone().unwrap_or_else(|| target.to_string());
    if target != head || tip != head.to_string() {
        return Err(StreamError::Failed(format!(
            "stream {name} reference or recorded tip does not match HEAD"
        )));
    }
    let upstream = match (&entry.remote, &entry.remote_branch) {
        (Some(remote), Some(branch)) => Some(format!("refs/remotes/{remote}/{branch}")),
        _ => state
            .default_branch
            .as_ref()
            .map(|branch| format!("refs/heads/{branch}")),
    };
    Ok(Some(UnsubmitStream {
        name: name.to_owned(),
        reference: named_ref(name),
        upstream,
    }))
}

/// Moves the detached HEAD and the recorded tip after unsubmit moves the stream reference.
/// INVARIANT: Each write accepts the old or the new commit, so unsubmit can repeat this step
/// after an interruption.
pub(crate) fn record_unsubmitted_head(
    paths: &WorkspacePaths,
    worktree: &str,
    repository: &GitRepository,
    name: &str,
    (old_head, new_head): (Oid, Oid),
) -> Result<(), StreamError> {
    let path = paths.streams_path();
    let mut state = read_streams_state_file(&path)
        .map_err(StreamError::Failed)?
        .ok_or_else(|| StreamError::Failed("named stream state is missing".to_owned()))?;
    let current = current_stream(&state, worktree)?;
    if current != name {
        return Err(StreamError::Failed(format!(
            "current stream is {current}, but the unsubmit belongs to {name}"
        )));
    }
    let entry = state
        .streams
        .get_mut(name)
        .ok_or_else(|| StreamError::Failed(format!("no such stream {name}")))?;
    let expected = [old_head.to_string(), new_head.to_string()];
    if entry
        .tip
        .as_ref()
        .is_some_and(|tip| !expected.contains(tip))
    {
        return Err(StreamError::Failed(format!(
            "stream {name} recorded tip changed before unsubmit completed"
        )));
    }
    let head = current_head(repository)?;
    if head != new_head {
        if head != old_head {
            return Err(StreamError::Failed(format!(
                "HEAD changed before stream {name} unsubmit completed"
            )));
        }
        repository
            .set_head_detached(new_head)
            .map_err(|error| StreamError::Failed(error.to_string()))?;
    }
    entry.tip = Some(new_head.to_string());
    write_streams_state_file(&path, &state).map_err(StreamError::Failed)
}

pub(crate) fn record_rebased_head(
    context: &WorkspaceContext,
    timestamp: &str,
    name: &str,
    old_head: Oid,
    new_head: Oid,
) -> Result<(), StreamError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, context, timestamp)?;
    let current = current_stream(&loaded.state, &context.worktree)?;
    if current != name {
        return Err(StreamError::Failed(format!(
            "current stream changed from {name} before rebase completed"
        )));
    }
    if context.repository.info().head_name.is_some()
        || current_head(&context.repository)? != new_head
    {
        return Err(StreamError::Failed(format!(
            "HEAD changed before stream {name} rebase state was recorded"
        )));
    }
    let reference_target = reference_target(&named_reference(&context.repository, name)?, name)?;
    if reference_target != new_head {
        return Err(StreamError::Failed(format!(
            "stream {name} reference changed before rebase state was recorded"
        )));
    }

    let previous_state = loaded.state.clone();
    let entry = loaded
        .state
        .streams
        .get_mut(name)
        .ok_or_else(|| StreamError::Failed(format!("no such stream {name}")))?;
    if let Some(tip) = &entry.tip {
        let metadata_tip = Oid::from_str(tip).map_err(|error| {
            StreamError::Failed(format!("stream {name} has an invalid tip: {error}"))
        })?;
        if metadata_tip == new_head {
            return Ok(());
        }
        if metadata_tip != old_head {
            return Err(StreamError::Failed(format!(
                "stream {name} metadata tip changed before rebase completed"
            )));
        }
    }
    entry.tip = Some(new_head.to_string());
    if let Err(write_error) = write_state(&loaded) {
        loaded.state = previous_state;
        let rollback = write_state(&loaded)
            .err()
            .map(|error| format!("; restoring stream state failed: {error}"))
            .unwrap_or_default();
        return Err(StreamError::Failed(format!(
            "could not record rebased tip for stream {name}: {write_error}{rollback}"
        )));
    }
    loaded.changed = false;
    Ok(())
}

pub fn record_published(
    context: &WorkspaceContext,
    timestamp: &str,
    remote: &str,
    branch: &str,
    tip: &str,
    explicit_target: Option<&str>,
) -> Result<(), StreamError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, context, timestamp)?;
    let name = current_stream(&loaded.state, &context.worktree)?.to_owned();
    let default_branch = loaded.state.default_branch.clone();
    let entry = loaded
        .state
        .streams
        .get_mut(&name)
        .ok_or_else(|| StreamError::Failed(format!("no such current stream {name}")))?;
    entry.remote = Some(remote.to_owned());
    entry.remote_branch = Some(branch.to_owned());
    entry
        .extra
        .insert("lastPushedTip".to_owned(), Value::String(tip.to_owned()));

    let source_ref = review_ref(branch);
    let existing_pr = entry
        .extra
        .get("pr")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let has_existing_target = existing_pr.get("targetRef").is_some_and(Value::is_string);
    let target_ref = explicit_target
        .map(review_ref)
        .or_else(|| {
            existing_pr
                .get("targetRef")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            default_branch
                .as_deref()
                .map(|branch| format!("refs/heads/{branch}"))
        });
    if name != DEFAULT_STREAM || explicit_target.is_some() || target_ref.is_some() {
        let mut pr = existing_pr;
        pr.insert("sourceRef".to_owned(), json!(source_ref));
        if let Some(target_ref) = target_ref {
            pr.insert("targetRef".to_owned(), json!(target_ref));
            if explicit_target.is_some() {
                pr.insert("targetSource".to_owned(), json!("explicit"));
            } else if !has_existing_target {
                pr.insert("targetSource".to_owned(), json!("repo-default"));
            }
        }
        pr.insert("lastSeenRemoteTip".to_owned(), json!(tip));
        let now = crate::review_export::current_utc_timestamp();
        if pr.get("boundAt").is_none_or(Value::is_null) {
            pr.insert("boundAt".to_owned(), json!(now));
        }
        pr.insert("updatedAt".to_owned(), json!(now));
        entry.extra.insert("pr".to_owned(), Value::Object(pr));
    }
    write_state(&loaded)
}

fn review_ref(value: &str) -> String {
    if value.starts_with("refs/") {
        value.to_owned()
    } else {
        format!("refs/heads/{value}")
    }
}

fn current_branch(info: &crate::git_engine::RepositoryInfo) -> Option<String> {
    info.head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn current_head(repository: &GitRepository) -> Result<Oid, StreamError> {
    repository
        .head_commit()
        .map_err(|error| StreamError::Failed(error.to_string()))
}

fn current_head_location(repository: &GitRepository) -> Result<HeadLocation, StreamError> {
    if let Some(branch) = current_branch(repository.info()) {
        return Ok(HeadLocation::Branch(branch));
    }
    let head = repository
        .info()
        .head
        .as_deref()
        .ok_or_else(|| StreamError::Failed("repository HEAD is unborn".to_owned()))?;
    let oid = Oid::from_str(head)
        .map_err(|error| StreamError::Failed(format!("invalid repository HEAD {head}: {error}")))?;
    Ok(HeadLocation::Detached(oid))
}

fn restore_head(repository: &GitRepository, location: &HeadLocation) -> Result<(), StreamError> {
    match location {
        HeadLocation::Branch(branch) => repository
            .checkout_branch(branch)
            .map_err(|error| StreamError::Failed(error.to_string())),
        HeadLocation::Detached(oid) => repository
            .checkout_detached(*oid)
            .map_err(|error| StreamError::Failed(error.to_string())),
    }
}

/// Restores HEAD without writing files, so uncommitted work stays in place.
fn restore_head_at_same_tip(
    repository: &GitRepository,
    original: &HeadLocation,
    tip: Oid,
) -> Result<(), StreamError> {
    match original {
        HeadLocation::Branch(branch) => repository.attach_branch(branch, tip),
        HeadLocation::Detached(oid) => repository.set_head_detached(*oid),
    }
    .map_err(|error| StreamError::Failed(error.to_string()))
}

fn write_state(loaded: &LoadedState) -> Result<(), StreamError> {
    write_streams_state_file(&loaded.path, &loaded.state).map_err(StreamError::Failed)
}

fn rollback_head(
    repository: &GitRepository,
    original: &HeadLocation,
    operation_error: StreamError,
    same_tip: Option<Oid>,
) -> StreamError {
    let restored = match same_tip {
        Some(tip) => restore_head_at_same_tip(repository, original, tip),
        None => restore_head(repository, original),
    };
    match restored {
        Ok(()) => operation_error,
        Err(rollback_error) => StreamError::Failed(format!(
            "{operation_error}; rollback failed: {rollback_error}"
        )),
    }
}

pub(crate) fn named_ref(name: &str) -> String {
    format!("{STREAM_REF_PREFIX}{name}")
}

/// Record a sidequest stream ref at the current HEAD without checking out
/// that stream in the origin worktree.
pub fn register_sidequest_stream(
    repo_root: &Path,
    name: &str,
    timestamp: &str,
) -> Result<String, StreamError> {
    if name == DEFAULT_STREAM || validate_changelist_name(name).is_err() {
        return Err(StreamError::Failed(format!(
            "stream name '{name}' is not valid for a sidequest"
        )));
    }
    let context = cli_workspace(repo_root, timestamp.to_owned())
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    register_sidequest_stream_with_context(&context, name, timestamp)
}

pub(crate) fn register_sidequest_stream_with_context(
    context: &WorkspaceContext,
    name: &str,
    timestamp: &str,
) -> Result<String, StreamError> {
    let _sample = crate::perf::sample("sidequest:create-stream");
    if name == DEFAULT_STREAM || validate_changelist_name(name).is_err() {
        return Err(StreamError::Failed(format!(
            "stream name '{name}' is not valid for a sidequest"
        )));
    }
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, context, timestamp)?;
    if loaded.state.streams.contains_key(name) {
        return Err(StreamError::Failed(format!("stream {name} already exists")));
    }
    let head = current_head(&context.repository)?;
    let reference = context
        .repository
        .update_reference_cas(&named_ref(name), head, None)
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    let tip = reference_target(&reference, name)?.to_string();
    loaded.state.streams.insert(
        name.to_owned(),
        StreamEntry {
            name: name.to_owned(),
            created_at: timestamp.to_owned(),
            tip: Some(tip.clone()),
            remote: None,
            remote_branch: None,
            extra: BTreeMap::new(),
        },
    );
    write_state(&loaded).inspect_err(|_| {
        let _ = context
            .repository
            .delete_reference(&named_ref(name), Some(head));
    })?;
    Ok(tip)
}

#[cfg(test)]
pub(crate) fn register_sidequest_worktree(
    repo_root: &Path,
    child_root: &Path,
    name: &str,
    timestamp: &str,
) -> Result<(), StreamError> {
    let context = cli_workspace(repo_root, timestamp.to_owned())
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    let child = GitRepository::discover(child_root)
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    register_sidequest_worktree_with_context(&context, &child, name, timestamp)
}

pub(crate) fn register_sidequest_worktree_with_context(
    context: &WorkspaceContext,
    child: &GitRepository,
    name: &str,
    timestamp: &str,
) -> Result<(), StreamError> {
    let _sample = crate::perf::sample("sidequest:register-worktree");
    if child.info().common_git_dir != context.repository.info().common_git_dir
        || child.info().git_dir == child.info().common_git_dir
        || !child.info().detached
    {
        return Err(StreamError::Failed(
            "sidequest must be a detached linked worktree of its origin".to_owned(),
        ));
    }
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, context, timestamp)?;
    let target = named_stream_target(&loaded, child, name)?;
    if current_head(child)? != target {
        return Err(StreamError::Failed(format!(
            "sidequest HEAD does not match stream {name}"
        )));
    }
    let worktree = worktree_name(child).map_err(|error| StreamError::Failed(error.to_string()))?;
    if let Some(current) = loaded.state.current.get(&worktree) {
        if current != DEFAULT_STREAM && current != name {
            return Err(StreamError::Failed(format!(
                "sidequest worktree is already owned by stream {current}"
            )));
        }
    }
    loaded.state.current.insert(worktree, name.to_owned());
    write_state(&loaded)
}

pub(crate) fn record_refreshed_sidequest(
    repo_root: &Path,
    child_root: &Path,
    name: &str,
) -> Result<(), StreamError> {
    let origin = GitRepository::discover(repo_root)
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    let child = GitRepository::discover(child_root)
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    record_refreshed_sidequest_with_repositories(origin, &child, name)
}

pub(crate) fn record_refreshed_sidequest_with_repositories(
    origin: GitRepository,
    child: &GitRepository,
    name: &str,
) -> Result<(), StreamError> {
    let timestamp = timestamp_now()?;
    let context = cli_workspace_from_repository(origin, timestamp.clone())
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    if child.info().common_git_dir != context.repository.info().common_git_dir
        || child.info().git_dir == child.info().common_git_dir
        || !child.info().detached
    {
        return Err(StreamError::Failed(
            "sidequest must be a detached linked worktree of its origin".to_owned(),
        ));
    }
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let mut loaded = load_state(&paths, &context, &timestamp)?;
    let worktree = worktree_name(child).map_err(|error| StreamError::Failed(error.to_string()))?;
    if current_stream(&loaded.state, &worktree)? != name {
        return Err(StreamError::Failed(format!(
            "sidequest worktree is not owned by stream {name}"
        )));
    }
    let head = current_head(child)?;
    if reference_target(&named_reference(child, name)?, name)? != head {
        return Err(StreamError::Failed(format!(
            "sidequest HEAD does not match stream {name}"
        )));
    }
    let entry = loaded
        .state
        .streams
        .get_mut(name)
        .ok_or_else(|| StreamError::Failed(format!("no such stream {name}")))?;
    if let Some(tip) = &entry.tip {
        let metadata_tip = Oid::from_str(tip).map_err(|error| {
            StreamError::Failed(format!("stream {name} has an invalid tip: {error}"))
        })?;
        if metadata_tip == head {
            return Ok(());
        }
        if !child
            .is_ancestor(metadata_tip, head)
            .map_err(|error| StreamError::Failed(error.to_string()))?
        {
            return Err(StreamError::Failed(format!(
                "stream {name} metadata tip is not an ancestor of its refreshed HEAD"
            )));
        }
    }
    entry.tip = Some(head.to_string());
    write_state(&loaded)
}

fn named_stream_target(
    loaded: &LoadedState,
    repository: &GitRepository,
    name: &str,
) -> Result<Oid, StreamError> {
    let entry = loaded
        .state
        .streams
        .get(name)
        .ok_or_else(|| StreamError::Failed(format!("no such stream {name}")))?;
    let reference = named_reference(repository, name)?;
    let target = reference_target(&reference, name)?;
    if let Some(tip) = &entry.tip {
        let metadata_tip = Oid::from_str(tip).map_err(|error| {
            StreamError::Failed(format!("stream {name} has an invalid tip: {error}"))
        })?;
        if metadata_tip != target {
            return Err(StreamError::Failed(format!(
                "stream {name} metadata tip does not match its Git reference"
            )));
        }
    }
    Ok(target)
}

fn named_reference(repository: &GitRepository, name: &str) -> Result<GitReference, StreamError> {
    repository
        .resolve_reference(&named_ref(name))
        .map_err(|error| StreamError::Failed(error.to_string()))
}

fn reference_target(reference: &GitReference, name: &str) -> Result<Oid, StreamError> {
    reference.target.ok_or_else(|| {
        StreamError::Failed(format!(
            "stream reference {name} does not point directly to a commit"
        ))
    })
}

fn default_branch(state: &StreamsState, repository: &GitRepository) -> Result<String, StreamError> {
    state
        .default_branch
        .clone()
        .or_else(|| current_branch(repository.info()))
        .ok_or_else(|| "no base branch recorded to return to".to_owned())
        .map_err(StreamError::Failed)
}

fn branch_target(repository: &GitRepository, branch: &str) -> Result<Oid, StreamError> {
    let reference = repository
        .resolve_reference(&format!("refs/heads/{branch}"))
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    reference_target(&reference, branch)
}

fn opened_count(context: &WorkspaceContext, timestamp: &str) -> Result<usize, StreamError> {
    context
        .store
        .read(timestamp.to_owned())
        .map(|state| {
            state
                .changelists
                .values()
                .map(|changelist| changelist.files.len())
                .sum()
        })
        .map_err(|error| StreamError::Failed(error.to_string()))
}

fn refuse_opened_switch(
    context: &WorkspaceContext,
    timestamp: &str,
    current: Oid,
    target: Oid,
    name: &str,
) -> Result<(), StreamError> {
    let _sample = crate::perf::sample("stream:check-opened");
    if current == target {
        return Ok(());
    }
    let opened = opened_count(context, timestamp)?;
    if opened > 0 {
        return Err(StreamError::Failed(format!(
            "{opened} opened file(s) would be left behind switching to {name}"
        )));
    }
    let changes = context
        .repository
        .changes_blocking_update(Some(target))
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    if !changes.is_empty() {
        return Err(StreamError::Failed(format!(
            "uncommitted changes would be left behind switching to {name}: {}",
            changes.join(", ")
        )));
    }
    Ok(())
}

fn list_streams(
    loaded: &LoadedState,
    context: &WorkspaceContext,
    _timestamp: &str,
) -> Result<Value, StreamError> {
    let _sample = crate::perf::sample("stream:list");
    let current = current_stream(&loaded.state, &context.worktree)?;
    let mut names: Vec<&String> = loaded.state.streams.keys().collect();
    names.sort_by(|left, right| {
        if left.as_str() == current {
            std::cmp::Ordering::Less
        } else if right.as_str() == current {
            std::cmp::Ordering::Greater
        } else {
            left.cmp(right)
        }
    });
    let records = names
        .into_iter()
        .map(|name| {
            let entry = &loaded.state.streams[name];
            let mut record = json!({
                "name": name,
                "current": name == current,
            });
            if let Some(remote_branch) = &entry.remote_branch {
                record["remote"] = json!(entry.remote.as_deref().unwrap_or("origin"));
                record["remoteBranch"] = json!(remote_branch);
            }
            record
        })
        .collect::<Vec<_>>();
    Ok(Value::Array(records))
}

fn create_stream(
    loaded: &mut LoadedState,
    context: &WorkspaceContext,
    name: &str,
    timestamp: &str,
) -> Result<Value, StreamError> {
    let _sample = crate::perf::sample("stream:create");
    let mut phases = crate::perf::Steps::start("stream:create-ref");
    if name == DEFAULT_STREAM || loaded.state.streams.contains_key(name) {
        return Err(StreamError::Failed(format!("stream {name} already exists")));
    }
    let original = current_head_location(&context.repository)?;
    let head = current_head(&context.repository)?;
    let reference = context
        .repository
        .update_reference_cas(&named_ref(name), head, None)
        .map_err(|error| StreamError::Failed(error.to_string()))?;
    phases.next("stream:checkout");
    // The new stream starts at HEAD. A checkout here would overwrite uncommitted work.
    let checkout_result = context
        .repository
        .set_head_detached(head)
        .map_err(|error| StreamError::Failed(error.to_string()));
    if let Err(error) = checkout_result {
        let cleanup = context
            .repository
            .delete_reference(&named_ref(name), Some(head));
        let rollback = restore_head_at_same_tip(&context.repository, &original, head);
        return Err(compose_cleanup_error(error, cleanup, rollback));
    }

    phases.next("stream:save-state");
    if loaded.state.default_branch.is_none() {
        loaded.state.default_branch = current_branch(context.repository.info());
    }
    loaded.state.streams.insert(
        name.to_owned(),
        StreamEntry {
            name: name.to_owned(),
            created_at: timestamp.to_owned(),
            tip: Some(reference_target(&reference, name)?.to_string()),
            remote: None,
            remote_branch: None,
            extra: BTreeMap::new(),
        },
    );
    loaded
        .state
        .current
        .insert(context.worktree.clone(), name.to_owned());
    if let Err(error) = write_state(loaded) {
        let cleanup = context
            .repository
            .delete_reference(&named_ref(name), Some(head));
        let rollback = restore_head_at_same_tip(&context.repository, &original, head);
        return Err(compose_cleanup_error(error, cleanup, rollback));
    }
    loaded.changed = false;
    Ok(json!([{
        "name": name,
        "current": true,
        "action": "created",
    }]))
}

fn switch_stream(
    loaded: &mut LoadedState,
    context: &WorkspaceContext,
    name: &str,
    timestamp: &str,
    action: &str,
) -> Result<Value, StreamError> {
    let _sample = crate::perf::sample("stream:switch");
    let target = if name == DEFAULT_STREAM {
        let branch = default_branch(&loaded.state, &context.repository)?;
        branch_target(&context.repository, &branch)?
    } else {
        named_stream_target(loaded, &context.repository, name)?
    };
    let current_head = current_head(&context.repository)?;
    refuse_opened_switch(context, timestamp, current_head, target, name)?;
    let original = current_head_location(&context.repository)?;

    let checkout_result = if name == DEFAULT_STREAM {
        let branch = default_branch(&loaded.state, &context.repository)?;
        if current_head == target {
            context.repository.attach_branch(&branch, target)
        } else {
            context.repository.checkout_branch(&branch)
        }
    } else if current_head == target {
        context.repository.set_head_detached(target)
    } else {
        context.repository.checkout_detached(target)
    };
    if let Err(error) = checkout_result {
        return Err(StreamError::Failed(error.to_string()));
    }

    let old_state = loaded.state.clone();
    if name == DEFAULT_STREAM && loaded.state.default_branch.is_none() {
        loaded.state.default_branch = Some(default_branch(&old_state, &context.repository)?);
    }
    loaded
        .state
        .current
        .insert(context.worktree.clone(), name.to_owned());
    if let Err(error) = write_state(loaded) {
        loaded.state = old_state;
        return Err(rollback_head(
            &context.repository,
            &original,
            error,
            (current_head == target).then_some(current_head),
        ));
    }
    loaded.changed = false;
    Ok(json!([{
        "name": name,
        "current": true,
        "action": action,
    }]))
}

fn delete_stream(
    loaded: &mut LoadedState,
    context: &WorkspaceContext,
    name: &str,
    timestamp: &str,
) -> Result<Value, StreamError> {
    let _sample = crate::perf::sample("stream:delete");
    if name == DEFAULT_STREAM {
        return Err(StreamError::Failed(
            "the default stream cannot be deleted".to_owned(),
        ));
    }
    let entry = loaded
        .state
        .streams
        .get(name)
        .ok_or_else(|| StreamError::Failed(format!("no such stream {name}")))?;
    let reference = named_reference(&context.repository, name)?;
    let target = reference_target(&reference, name)?;
    if let Some(tip) = &entry.tip {
        let metadata_tip = Oid::from_str(tip).map_err(|error| {
            StreamError::Failed(format!("stream {name} has an invalid tip: {error}"))
        })?;
        if metadata_tip != target {
            return Err(StreamError::Failed(format!(
                "stream {name} metadata tip does not match its Git reference"
            )));
        }
    }

    let current = current_stream(&loaded.state, &context.worktree)?;
    if current == name {
        let default_target = {
            let branch = default_branch(&loaded.state, &context.repository)?;
            branch_target(&context.repository, &branch)?
        };
        let current_head = current_head(&context.repository)?;
        refuse_opened_switch(
            context,
            timestamp,
            current_head,
            default_target,
            DEFAULT_STREAM,
        )?;
    }

    context
        .repository
        .delete_reference(&named_ref(name), Some(target))
        .map_err(|error| StreamError::Failed(error.to_string()))?;

    if current == name {
        if let Err(error) = switch_stream(loaded, context, DEFAULT_STREAM, timestamp, "switched") {
            let cleanup = context
                .repository
                .update_reference_cas(&named_ref(name), target, None);
            return Err(compose_reference_restore_error(error, cleanup));
        }
    }

    let removed = loaded.state.streams.remove(name);
    if let Err(error) = write_state(loaded) {
        let operation = match removed {
            Some(removed) => {
                loaded.state.streams.insert(name.to_owned(), removed);
                error
            }
            None => StreamError::Failed(format!(
                "{error}; rollback failed: stream entry was unexpectedly absent"
            )),
        };
        let cleanup = context
            .repository
            .update_reference_cas(&named_ref(name), target, None);
        return Err(compose_reference_restore_error(operation, cleanup));
    }
    loaded.changed = false;
    Ok(json!([{
        "name": name,
        "action": "deleted",
    }]))
}

fn unbind_stream(
    loaded: &mut LoadedState,
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<Value, StreamError> {
    let name = current_stream(&loaded.state, &context.worktree)?.to_owned();
    let restored_branch = if name == DEFAULT_STREAM {
        let entry = context
            .repository
            .local_config_entry("init.defaultBranch")
            .map_err(|error| StreamError::Failed(error.to_string()))?;
        let value = entry
            .and_then(|entry| entry.value)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                StreamError::Failed(
                    "stream unbind on the default stream requires git config init.defaultBranch"
                        .to_owned(),
                )
            })?;
        Some(value)
    } else {
        None
    };
    let entry = loaded
        .state
        .streams
        .get_mut(&name)
        .ok_or_else(|| StreamError::Failed(format!("no such current stream {name}")))?;
    let remote = entry.remote.clone().unwrap_or_else(|| "origin".to_owned());
    entry.remote_branch = restored_branch.clone();
    if let Some(branch) = &restored_branch {
        loaded.state.default_branch = Some(branch.clone());
    }
    write_state(loaded)?;
    loaded.changed = false;
    let mut record = json!({
        "name": name,
        "action": "unbound",
        "remote": remote,
    });
    if let Some(branch) = restored_branch {
        record["remoteBranch"] = json!(branch);
    }
    let _ = timestamp;
    Ok(json!([record]))
}

fn compose_cleanup_error(
    operation: StreamError,
    cleanup: Result<(), crate::git_engine::GitRepositoryError>,
    rollback: Result<(), StreamError>,
) -> StreamError {
    let mut message = operation.to_string();
    if let Err(error) = cleanup {
        message.push_str(&format!("; cleanup failed: {error}"));
    }
    if let Err(error) = rollback {
        message.push_str(&format!("; rollback failed: {error}"));
    }
    StreamError::Failed(message)
}

fn compose_reference_restore_error(
    operation: StreamError,
    restore: Result<GitReference, crate::git_engine::GitRepositoryError>,
) -> StreamError {
    match restore {
        Ok(_) => operation,
        Err(error) => {
            StreamError::Failed(format!("{operation}; reference restore failed: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cli_workspace, create_stream, current_stream_name, load_state, named_ref,
        register_sidequest_worktree, run, submit_target, switch_stream, worktree_name, write_state,
        WorkspacePaths, DEFAULT_STREAM,
    };
    use crate::git_engine::GitRepository;
    use crate::test_support::{Required, RequiredErr};
    use git2::{Oid, Repository, Signature};
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};

    struct TestRepository {
        path: PathBuf,
    }

    impl TestRepository {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("soda-stream-core-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).required("create stream test repository");
            let repository = Repository::init(&path).required("initialize stream test repository");
            repository
                .config()
                .required("read stream test config")
                .set_bool("core.autocrlf", false)
                .required("keep stream test bytes deterministic");
            fs::write(path.join("file.txt"), b"base\n").required("write stream test file");
            let mut index = repository.index().required("read stream test index");
            index
                .add_path(Path::new("file.txt"))
                .required("stage stream test file");
            let tree_id = index.write_tree().required("write stream test tree");
            index.write().required("persist stream test index");
            let tree = repository
                .find_tree(tree_id)
                .required("find stream test tree");
            let signature = Signature::now("Soda Stream Test", "stream@example.invalid")
                .required("create stream test signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "stream test root",
                    &tree,
                    &[],
                )
                .required("create stream test commit");
            Self { path }
        }

        fn run(&self, args: &[&str]) -> Value {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
            run(&args, &self.path).required("run stream command")
        }

        fn remote(&self, name: &str, branch: &str) {
            let path = self.path.join(".git").join(format!("{name}.git"));
            let remote = git2::build::RepoBuilder::new()
                .bare(true)
                .clone(self.path.to_str().required("fixture path"), &path)
                .required("create fixture remote");
            let tip = remote
                .head()
                .required("remote HEAD")
                .peel_to_commit()
                .required("remote commit");
            remote.branch(branch, &tip, false).required("remote branch");
            repository(&self.path)
                .remote(name, path.to_str().required("remote path"))
                .required("register fixture remote");
        }

        fn sidequest(&self, name: &str) -> PathBuf {
            let home = self.path.join(".sd").join("test-home");
            let started = crate::sidequest_start::run(
                &[
                    "start".to_owned(),
                    name.to_owned(),
                    "-s".to_owned(),
                    "off".to_owned(),
                ],
                &self.path,
                &home,
            )
            .required("start native sidequest");
            PathBuf::from(started[0]["path"].as_str().required("child path"))
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn repository(path: &Path) -> Repository {
        Repository::open(path).required("open stream test repository")
    }

    fn stream_file(path: &Path) -> Value {
        let content =
            fs::read_to_string(path.join(".sd").join("streams.json")).required("read stream state");
        serde_json::from_str(&content).required("parse stream state")
    }

    fn staged_pending(path: &Path) -> Oid {
        fs::write(path.join("file.txt"), b"staged pending\n").required("write staged content");
        let git = repository(path);
        let mut index = git.index().required("open staged index");
        index
            .add_path(Path::new("file.txt"))
            .required("stage content");
        index.write().required("persist staged content");
        let tree = index.write_tree().required("capture staged tree");
        fs::write(path.join("file.txt"), b"working pending\n").required("write working content");
        fs::write(path.join("added.txt"), b"added pending\n").required("write added content");
        tree
    }

    fn assert_staged_pending(path: &Path, tree: Oid) {
        assert_eq!(
            fs::read(path.join("file.txt")).required("read pending file"),
            b"working pending\n"
        );
        assert_eq!(
            fs::read(path.join("added.txt")).required("read added file"),
            b"added pending\n"
        );
        assert_eq!(
            repository(path)
                .index()
                .required("read preserved index")
                .write_tree()
                .required("read preserved tree"),
            tree
        );
    }

    #[test]
    fn same_tip_switch_preserves_staged_and_working_content_between_attached_and_named_streams() {
        let fixture = TestRepository::new();
        fixture.run(&["create", "feature"]);
        fixture.run(&["switch", DEFAULT_STREAM]);
        let original = repository(&fixture.path)
            .head()
            .required("original HEAD")
            .name()
            .required("original branch")
            .to_owned();
        let tree = staged_pending(&fixture.path);
        fixture.run(&["switch", "feature"]);
        assert_staged_pending(&fixture.path, tree);
        assert!(repository(&fixture.path)
            .head_detached()
            .required("named attachment"));
        fixture.run(&["switch", DEFAULT_STREAM]);
        assert_staged_pending(&fixture.path, tree);
        assert_eq!(
            repository(&fixture.path)
                .head()
                .required("restored HEAD")
                .name()
                .required("restored branch"),
            original
        );
    }

    #[test]
    fn create_preserves_staged_and_working_content() {
        let fixture = TestRepository::new();
        let tree = staged_pending(&fixture.path);
        fixture.run(&["create", "feature"]);
        assert_staged_pending(&fixture.path, tree);
        assert_eq!(stream_file(&fixture.path)["current"]["main"], "feature");
        assert!(repository(&fixture.path)
            .head_detached()
            .required("named attachment"));
    }

    #[test]
    fn create_failed_state_write_preserves_staged_content_and_original_attachment() {
        let fixture = TestRepository::new();
        fixture.run(&[]);
        let head_name = || {
            repository(&fixture.path)
                .head()
                .required("HEAD")
                .name()
                .required("attachment")
                .to_owned()
        };
        let original_head = head_name();
        let tree = staged_pending(&fixture.path);
        let context = cli_workspace(&fixture.path, "1").required("open create context");
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let mut loaded = load_state(&paths, &context, "1").required("load create state");
        loaded.path = fixture.path.join(".sd");
        create_stream(&mut loaded, &context, "feature", "1")
            .required_err("replacing a directory must fail");
        assert_staged_pending(&fixture.path, tree);
        assert_eq!(head_name(), original_head);
        assert!(repository(&fixture.path)
            .find_reference(&named_ref("feature"))
            .is_err());
    }

    #[test]
    fn same_tip_switch_failed_state_write_preserves_staged_content_and_original_attachment() {
        for destination in ["feature", DEFAULT_STREAM] {
            let fixture = TestRepository::new();
            fixture.run(&["create", "feature"]);
            if destination == "feature" {
                fixture.run(&["switch", DEFAULT_STREAM]);
            }
            let original_head = repository(&fixture.path)
                .head()
                .required("original HEAD")
                .name()
                .required("original attachment")
                .to_owned();
            let original = stream_file(&fixture.path);
            let tree = staged_pending(&fixture.path);
            let context = cli_workspace(&fixture.path, "1").required("open switch context");
            let paths = WorkspacePaths::new(context.store.workspace_root());
            let mut loaded = load_state(&paths, &context, "1").required("load switch state");
            loaded.path = fixture.path.join(".sd");
            switch_stream(&mut loaded, &context, destination, "1", "switched")
                .required_err("replacing a directory must fail");
            assert_staged_pending(&fixture.path, tree);
            assert_eq!(stream_file(&fixture.path), original);
            assert_eq!(
                repository(&fixture.path)
                    .head()
                    .required("rolled back HEAD")
                    .name()
                    .required("rolled back attachment"),
                original_head
            );
        }
    }

    #[test]
    fn different_tip_switch_refuses_auto_discovered_worktree_and_index_changes() {
        for staged in [false, true] {
            let fixture = TestRepository::new();
            fixture.run(&["create", "feature"]);
            fixture.run(&["switch", DEFAULT_STREAM]);
            let git = repository(&fixture.path);
            let parent = git
                .head()
                .required("base HEAD")
                .peel_to_commit()
                .required("base commit");
            fs::write(fixture.path.join("file.txt"), b"next baseline\n")
                .required("write next baseline");
            let mut index = git.index().required("baseline index");
            index
                .add_path(Path::new("file.txt"))
                .required("stage next baseline");
            index.write().required("persist next baseline");
            let tree = git
                .find_tree(index.write_tree().required("next tree"))
                .required("read next tree");
            let signature = Signature::now("Soda Stream Test", "stream@example.invalid")
                .required("test signature");
            let head = git
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "next baseline",
                    &tree,
                    &[&parent],
                )
                .required("advance default");
            let state = stream_file(&fixture.path);
            fs::write(fixture.path.join("file.txt"), b"reviewed pending\n")
                .required("write pending");
            if staged {
                index
                    .add_path(Path::new("file.txt"))
                    .required("stage pending");
                index.write().required("persist pending");
            }
            let before = index.write_tree().required("pending tree");
            let error = run(&["switch".to_owned(), "feature".to_owned()], &fixture.path)
                .required_err("dirty different-tip switch must refuse");
            assert_eq!(
                error.to_string(),
                "uncommitted changes would be left behind switching to feature: file.txt"
            );
            assert_eq!(
                fs::read(fixture.path.join("file.txt")).required("preserved bytes"),
                b"reviewed pending\n"
            );
            assert_eq!(
                repository(&fixture.path)
                    .index()
                    .required("preserved index")
                    .write_tree()
                    .required("preserved tree"),
                before
            );
            assert_eq!(git.head().required("preserved HEAD").target(), Some(head));
            assert_eq!(stream_file(&fixture.path), state);
        }
    }

    #[test]
    fn existing_sidequest_explicit_stream_selection_preserves_pending_content() {
        let fixture = TestRepository::new();
        fixture.run(&[]);
        let child = fixture.sidequest("legacy");
        let child_git = GitRepository::discover(&child).required("child repository");
        let key = worktree_name(&child_git).required("child key");
        let context = cli_workspace(&fixture.path, "1").required("origin context");
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let mut loaded = load_state(&paths, &context, "1").required("origin state");
        loaded.state.current.remove(&key);
        write_state(&loaded).required("model the legacy missing owner");
        let tree = staged_pending(&child);
        run(&["switch".to_owned(), "legacy".to_owned()], &child)
            .required("select registered stream");
        assert_staged_pending(&child, tree);
        assert_eq!(stream_file(&fixture.path)["current"][&key], "legacy");
        assert_eq!(
            stream_file(&fixture.path)["current"]["main"],
            DEFAULT_STREAM
        );
        assert_eq!(
            repository(&fixture.path)
                .head()
                .required("origin HEAD")
                .target(),
            child_git
                .info()
                .head
                .as_deref()
                .map(|head| Oid::from_str(head).required("child tip"))
        );
    }

    #[test]
    fn child_registration_rejects_invalid_worktree_identity_and_conflicting_ownership() {
        let fixture = TestRepository::new();
        fixture.run(&[]);
        let child = fixture.sidequest("owned");
        let context = cli_workspace(&fixture.path, "1").required("origin context");
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let mut loaded = load_state(&paths, &context, "1").required("origin state");
        let original = stream_file(&fixture.path);
        let error = register_sidequest_worktree(&fixture.path, &fixture.path, "owned", "1")
            .required_err("main checkout is not a linked child");
        assert_eq!(
            error.to_string(),
            "sidequest must be a detached linked worktree of its origin"
        );
        assert_eq!(stream_file(&fixture.path), original);
        let unrelated = TestRepository::new();
        let error = register_sidequest_worktree(&fixture.path, &unrelated.path, "owned", "1")
            .required_err("unrelated checkout is not a child");
        assert_eq!(
            error.to_string(),
            "sidequest must be a detached linked worktree of its origin"
        );
        assert_eq!(stream_file(&fixture.path), original);
        let child_git = GitRepository::discover(&child).required("child repository");
        let key = worktree_name(&child_git).required("child key");
        loaded.state.current.insert(key, "other".to_owned());
        write_state(&loaded).required("model conflicting ownership");
        let before = stream_file(&fixture.path);
        let error = register_sidequest_worktree(&fixture.path, &child, "owned", "1")
            .required_err("conflicting owner must refuse");
        assert_eq!(
            error.to_string(),
            "sidequest worktree is already owned by stream other"
        );
        assert_eq!(stream_file(&fixture.path), before);
        loaded
            .state
            .streams
            .get_mut("owned")
            .required("owned stream")
            .tip = Some(Oid::ZERO_SHA1.to_string());
        write_state(&loaded).required("model inconsistent tip");
        let before = stream_file(&fixture.path);
        let error = register_sidequest_worktree(&fixture.path, &child, "owned", "1")
            .required_err("inconsistent metadata must refuse");
        assert_eq!(
            error.to_string(),
            "stream owned metadata tip does not match its Git reference"
        );
        assert_eq!(stream_file(&fixture.path), before);
    }

    #[test]
    fn ordinary_detached_default_still_refuses_submit() {
        let fixture = TestRepository::new();
        fixture.run(&[]);
        let git = repository(&fixture.path);
        let head = git
            .head()
            .required("default HEAD")
            .target()
            .required("default tip");
        git.set_head_detached(head)
            .required("detach ordinary checkout");
        let context = cli_workspace(&fixture.path, "1").required("detached context");
        assert_eq!(
            submit_target(&context, "1")
                .map(|_| ())
                .required_err("unregistered detached default must refuse")
                .to_string(),
            "cannot submit on detached HEAD"
        );
        assert_eq!(git.head().required("unchanged HEAD").target(), Some(head));
    }

    #[test]
    fn current_stream_name_reads_default_without_persisting_missing_state() {
        let fixture = TestRepository::new();
        let context = crate::workspace_init::cli_workspace(&fixture.path, "1")
            .required("initialize stream test workspace");
        let stream_state_path = fixture.path.join(".sd").join("streams.json");
        if stream_state_path.exists() {
            fs::remove_file(&stream_state_path).required("remove stream state for read test");
        }

        assert_eq!(
            current_stream_name(&context, "2").required("read current stream"),
            DEFAULT_STREAM
        );
        assert!(!stream_state_path.exists());
    }

    #[test]
    fn current_stream_name_reads_nondefault_stream() {
        let fixture = TestRepository::new();
        fixture.run(&["create", "feature"]);
        fixture.run(&["switch", "feature"]);
        let context = crate::workspace_init::cli_workspace(&fixture.path, "1")
            .required("initialize stream test workspace");

        assert_eq!(
            current_stream_name(&context, "2").required("read current stream"),
            "feature"
        );
    }

    #[test]
    fn stream_list_create_switch_and_delete_keep_refs_and_current_metadata_in_sync() {
        let fixture = TestRepository::new();
        assert_eq!(
            fixture.run(&[]),
            serde_json::json!([{ "name": DEFAULT_STREAM, "current": true }])
        );

        fixture.run(&["create", "feature"]);
        let git = repository(&fixture.path);
        assert!(git.find_reference("refs/sd/streams/feature").is_ok());
        assert!(git.head_detached().required("read detached named stream"));
        assert_eq!(
            fixture.run(&["list"]),
            serde_json::json!([
                { "name": "feature", "current": true },
                { "name": DEFAULT_STREAM, "current": false }
            ])
        );

        fixture.run(&["switch", DEFAULT_STREAM]);
        assert!(!repository(&fixture.path)
            .head_detached()
            .required("read restored default stream attachment"));
        fixture.run(&["delete", "feature"]);
        assert!(repository(&fixture.path)
            .find_reference("refs/sd/streams/feature")
            .is_err());
        let state = stream_file(&fixture.path);
        assert_eq!(state["current"]["main"], DEFAULT_STREAM);
        assert!(state["streams"].get("feature").is_none());
    }

    #[test]
    fn stream_create_and_switch_restore_the_recorded_default_branch() {
        let fixture = TestRepository::new();
        let git =
            GitRepository::discover(&fixture.path).required("discover stream test repository");
        let branch = git
            .info()
            .head_name
            .as_deref()
            .and_then(|name| name.strip_prefix("refs/heads/"))
            .required("read default branch")
            .to_owned();
        fixture.run(&["create", "detached"]);
        fixture.run(&["switch", DEFAULT_STREAM]);
        assert_eq!(
            GitRepository::discover(&fixture.path)
                .required("rediscover stream test repository")
                .info()
                .head_name
                .as_deref()
                .and_then(|name| name.strip_prefix("refs/heads/")),
            Some(branch.as_str())
        );
        assert_eq!(
            stream_file(&fixture.path)["defaultBranch"],
            Value::String(branch)
        );
    }

    #[test]
    fn stream_bind_and_unbind_cover_default_and_named_branch_bindings() {
        let fixture = TestRepository::new();
        fixture.remote("origin", "user/supermem613/foo");
        repository(&fixture.path)
            .config()
            .required("read stream test config")
            .set_str("init.defaultBranch", "main")
            .required("set stream default branch config");

        fixture.run(&["bind", "origin/user/supermem613/foo"]);
        let state = stream_file(&fixture.path);
        assert_eq!(state["streams"]["default"]["remote"], "origin");
        assert_eq!(
            state["streams"]["default"]["remoteBranch"],
            "user/supermem613/foo"
        );
        fixture.run(&["unbind"]);
        let state = stream_file(&fixture.path);
        assert_eq!(state["defaultBranch"], "main");
        assert_eq!(state["streams"]["default"]["remoteBranch"], "main");

        fixture.run(&["create", "feature"]);
        fixture.remote("upstream", "topic");
        fixture.run(&["bind", "upstream/topic"]);
        fixture.run(&["unbind"]);
        let state = stream_file(&fixture.path);
        assert!(state["streams"]["feature"].get("remoteBranch").is_none());
    }

    #[test]
    fn stream_invalid_shapes_and_refusals_fail_before_mutation() {
        let fixture = TestRepository::new();
        let invalid = run(&["bind".to_owned(), "origin".to_owned()], &fixture.path)
            .required_err("invalid bind must fail");
        assert!(invalid.to_string().contains("<remote>/<branch>"));
        assert!(!fixture.path.join(".sd").exists());

        fixture.run(&["create", "feature"]);
        let before = stream_file(&fixture.path);
        let missing = run(&["switch".to_owned(), "missing".to_owned()], &fixture.path)
            .required_err("missing stream must fail");
        assert!(missing.to_string().contains("no such stream"));
        assert_eq!(stream_file(&fixture.path), before);

        let cannot_delete_default = run(
            &["delete".to_owned(), DEFAULT_STREAM.to_owned()],
            &fixture.path,
        )
        .required_err("default deletion must fail");
        assert!(cannot_delete_default
            .to_string()
            .contains("default stream cannot be deleted"));
    }

    #[test]
    fn stream_unbind_default_requires_config_before_metadata_mutation() {
        let fixture = TestRepository::new();
        fixture.remote("origin", "topic");
        fixture.run(&["bind", "origin/topic"]);
        let before = stream_file(&fixture.path);
        let error = run(&["unbind".to_owned()], &fixture.path)
            .required_err("missing default branch config must fail");
        assert!(error.to_string().contains("init.defaultBranch"));
        assert_eq!(stream_file(&fixture.path), before);
    }

    #[test]
    fn stream_switch_refuses_opened_files_before_detaching_head() {
        let fixture = TestRepository::new();
        fixture.run(&["create", "feature"]);
        let git_repository = repository(&fixture.path);
        fs::write(fixture.path.join("file.txt"), b"feature\n")
            .required("write stream test second commit file");
        let mut index = git_repository
            .index()
            .required("read stream test second commit index");
        index
            .add_path(Path::new("file.txt"))
            .required("stage stream test second commit file");
        let tree_id = index
            .write_tree()
            .required("write stream test second commit tree");
        index
            .write()
            .required("persist stream test second commit index");
        let tree = git_repository
            .find_tree(tree_id)
            .required("find stream test second commit tree");
        let parent = git_repository
            .head()
            .required("read stream test second commit parent")
            .peel_to_commit()
            .required("read stream test second commit parent commit");
        let signature = Signature::now("Soda Stream Test", "stream@example.invalid")
            .required("create stream test second commit signature");
        git_repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "stream test second commit",
                &tree,
                &[&parent],
            )
            .required("create stream test second commit");
        let pending = crate::workspace::default_pending_state("test");
        let mut pending = pending;
        pending
            .changelists
            .get_mut("default")
            .required("read default changelist")
            .files
            .push(crate::sidecar::OpenedFile {
                workspace_path: "file.txt".to_owned(),
                depot_path: "//depot/file.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "test".to_owned(),
                auto: None,
                moved_from: None,
            });
        let path = fixture.path.join(".sd").join("worktrees").join("main");
        fs::create_dir_all(&path).required("create pending sidecar directory");
        crate::sidecar::write_pending(&path.join("pending.json"), &pending)
            .required("write pending stream test state");
        let before = repository(&fixture.path)
            .head()
            .required("read named stream head")
            .target()
            .required("read named stream head target")
            .to_string();
        let error = run(
            &["switch".to_owned(), DEFAULT_STREAM.to_owned()],
            &fixture.path,
        )
        .required_err("opened stream switch must fail");
        assert!(error.to_string().contains("opened file"));
        assert_eq!(
            GitRepository::discover(&fixture.path)
                .required("rediscover unchanged stream repository")
                .info()
                .head
                .as_deref(),
            Some(before.as_str())
        );
        assert!(repository(&fixture.path)
            .head_detached()
            .required("read unchanged named stream attachment"));
    }

    #[test]
    fn stream_list_does_not_persist_synthesized_defaults_to_disk() {
        let fixture = TestRepository::new();
        let streams_path = fixture.path.join(".sd").join("streams.json");
        let _ = fs::remove_file(&streams_path);
        assert!(!streams_path.exists());

        let output = run(&[], &fixture.path).required("list streams without streams.json");
        let records = output.as_array().required("stream list array");
        assert!(
            records
                .iter()
                .any(|record| record["name"] == DEFAULT_STREAM),
            "in-memory default stream must be listed: {records:?}"
        );
        assert!(
            !streams_path.exists(),
            "sd stream list must not create .sd/streams.json"
        );

        // Also verify a partial streams.json missing `defaultBranch` / worktree current
        // is synthesized in memory without mutating disk bytes.
        let minimal = br#"{"schemaVersion":4,"streams":{"default":{"name":"default","createdAt":"1"}},"current":{}}"#;
        fs::write(&streams_path, minimal).required("write minimal streams.json");
        let output = run(&[], &fixture.path).required("list streams with minimal streams.json");
        let records = output.as_array().required("stream list array");
        assert!(records
            .iter()
            .any(|record| record["name"] == DEFAULT_STREAM));
        assert_eq!(
            fs::read(&streams_path).required("read streams.json after list"),
            minimal,
            "sd stream list must not rewrite .sd/streams.json"
        );
    }
}
