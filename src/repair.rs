use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::git_engine::{GitRepository, GitRepositoryError, GitTreeEntry};
use crate::sidecar::{self, WorkspaceState, STATE_VERSION};
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum RepairError {
    Invalid(String),
    Failed(String),
}

pub fn run(args: &[String], repo_root: &Path) -> Result<Value, RepairError> {
    let options = parse_args(args)?;
    let repository = GitRepository::discover(repo_root)
        .map_err(|error| RepairError::Failed(error.to_string()))?;
    if options.publish {
        crate::config::require_push_allowed(&repository)
            .map_err(|error| RepairError::Failed(error.to_string()))?;
    }
    let branch = current_branch(&repository);
    let ours = match repository.info().head.as_deref() {
        Some(head) => Oid::from_str(head).map_err(|error| {
            RepairError::Failed(format!("invalid repository HEAD {head}: {error}"))
        })?,
        None => {
            return Err(RepairError::Failed(format!(
                "local branch {branch} has no commits."
            )));
        }
    };

    let paths = WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir).ok_or_else(
        || RepairError::Failed("repository common Git directory has no parent".to_owned()),
    )?;
    let timestamp = timestamp_now()?;
    let (remote, target) = read_binding(&paths.streams_path(), &branch)?;
    let upstream = format!("{remote}/{target}");
    let expected_branch = target.clone();

    if repository.info().detached
        || repository
            .info()
            .head_name
            .as_deref()
            .and_then(|name| name.strip_prefix("refs/heads/"))
            != Some(expected_branch.as_str())
    {
        return Ok(data(refused_record(RefusedRecordInput {
            branch: &branch,
            remote: &remote,
            target: &target,
            upstream: &upstream,
            reason: "branch-safety",
            current: &branch,
            incoming: None,
            ahead: 0,
            behind: 0,
            publish_plan: branch_safety_plan(&branch, &expected_branch, repository.info().detached),
            merge_base: None,
            unioned_paths: None,
            integrated_paths: None,
        })));
    }

    if options.preview {
        let preview = fetch_target_isolated(&repository, &remote, &target)?;
        let Some(preview) = preview else {
            let ahead = repository
                .count_commits(None)
                .map_err(|error| RepairError::Failed(error.to_string()))?;
            return Ok(data(record_with_details(RepairRecordInput {
                status: "preview",
                branch: &branch,
                remote: &remote,
                target: &target,
                upstream: &upstream,
                tip: None,
                worktree_updated: false,
                published: false,
                pushed: false,
                detail: &RepairDetail {
                    reason: "default-stream-divergence".to_owned(),
                    current: Some(ours.to_string()),
                    incoming: None,
                    merge_base: None,
                    ahead,
                    behind: 0,
                    publish_plan: format!("{branch} has no remote repair target at {upstream}."),
                    binding_remote: remote.clone(),
                    binding_remote_branch: target.clone(),
                    unioned_paths: Vec::new(),
                    integrated_paths: Vec::new(),
                    conflict_paths: Vec::new(),
                },
            })));
        };
        let detail = inspect_detail(&preview.repository, ours, preview.theirs)?;
        let action = repair_action(&preview.repository, ours, preview.theirs)?;
        return Ok(data(record_with_details(RepairRecordInput {
            status: "preview",
            branch: &branch,
            remote: &remote,
            target: &target,
            upstream: &upstream,
            tip: None,
            worktree_updated: false,
            published: false,
            pushed: false,
            detail: &RepairDetail {
                publish_plan: publish_plan(options.publish, action, &branch, &upstream),
                binding_remote: remote.clone(),
                binding_remote_branch: target.clone(),
                ..detail
            },
        })));
    }

    let theirs = fetch_target(&repository, &remote, &target)?;
    let Some(theirs) = theirs else {
        let ahead = repository
            .count_commits(None)
            .map_err(|error| RepairError::Failed(error.to_string()))?;
        return Ok(data(record_with_details(RepairRecordInput {
            status: "refused",
            branch: &branch,
            remote: &remote,
            target: &target,
            upstream: &upstream,
            tip: None,
            worktree_updated: false,
            published: false,
            pushed: false,
            detail: &RepairDetail {
                reason: "default-stream-divergence".to_owned(),
                current: Some(ours.to_string()),
                incoming: None,
                merge_base: None,
                ahead,
                behind: 0,
                publish_plan: format!("{branch} has no remote repair target at {upstream}."),
                binding_remote: remote.clone(),
                binding_remote_branch: target.clone(),
                unioned_paths: Vec::new(),
                integrated_paths: Vec::new(),
                conflict_paths: Vec::new(),
            },
        })));
    };

    let detail = inspect_detail(&repository, ours, theirs)?;
    let action = repair_action(&repository, ours, theirs)?;

    if worktree_is_dirty(&repository)? {
        return Ok(data(refused_record(RefusedRecordInput {
            branch: &branch,
            remote: &remote,
            target: &target,
            upstream: &upstream,
            reason: "default-stream-divergence",
            current: &ours.to_string(),
            incoming: Some(theirs),
            ahead: detail.ahead,
            behind: detail.behind,
            publish_plan: publish_plan(options.publish, RepairAction::Refuse, &branch, &upstream),
            merge_base: detail
                .merge_base
                .as_deref()
                .and_then(|value| Oid::from_str(value).ok()),
            unioned_paths: Some(detail.unioned_paths),
            integrated_paths: Some(detail.integrated_paths),
        })));
    }

    if action == RepairAction::Refuse {
        return Ok(data(refused_record(RefusedRecordInput {
            branch: &branch,
            remote: &remote,
            target: &target,
            upstream: &upstream,
            reason: "default-stream-divergence",
            current: &ours.to_string(),
            incoming: Some(theirs),
            ahead: detail.ahead,
            behind: detail.behind,
            publish_plan: publish_plan(options.publish, action, &branch, &upstream),
            merge_base: detail
                .merge_base
                .as_deref()
                .and_then(|value| Oid::from_str(value).ok()),
            unioned_paths: Some(detail.unioned_paths),
            integrated_paths: Some(detail.integrated_paths),
        })));
    }

    let published = options.publish && action == RepairAction::Ahead;
    if published {
        crate::config::require_push_allowed(&repository)
            .map_err(|error| RepairError::Failed(error.to_string()))?;
        let target_ref = format!("refs/heads/{target}");
        let refspec = format!("refs/heads/{branch}:{target_ref}");
        repository
            .push_remote_pinned(&remote, &[refspec.as_str()], &target_ref, ours, None)
            .map_err(|error| {
                RepairError::Failed(format!("git push {remote} {target} failed: {error}"))
            })?;
    }

    let tip = if action == RepairAction::FastForward {
        let reference = format!("refs/heads/{branch}");
        repository
            .checkout_reference_cas(&reference, ours, theirs, true)
            .map_err(|error| {
                RepairError::Failed(format!(
                    "cannot fast-forward {branch} to {upstream}: {error}"
                ))
            })?;
        theirs
    } else {
        ours
    };

    update_streams(
        &paths.streams_path(),
        &remote,
        &target,
        &branch,
        &tip,
        published,
        &timestamp,
    )?;
    update_workspace_state(&paths, &worktree_name(&repository), &tip, &timestamp)?;

    Ok(data(record_with_details(RepairRecordInput {
        status: action.as_str(),
        branch: &branch,
        remote: &remote,
        target: &target,
        upstream: &upstream,
        tip: Some(tip),
        worktree_updated: action == RepairAction::FastForward,
        published,
        pushed: published,
        detail: &RepairDetail {
            publish_plan: publish_plan(options.publish, action, &branch, &upstream),
            ..detail
        },
    })))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RepairAction {
    UpToDate,
    Ahead,
    FastForward,
    Refuse,
}

impl RepairAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::UpToDate => "up-to-date",
            Self::Ahead => "ahead",
            Self::FastForward => "fast-forward",
            Self::Refuse => "refuse",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct RepairOptions {
    preview: bool,
    publish: bool,
}

#[derive(Clone, Debug)]
struct RepairDetail {
    reason: String,
    current: Option<String>,
    incoming: Option<String>,
    merge_base: Option<String>,
    ahead: usize,
    behind: usize,
    publish_plan: String,
    binding_remote: String,
    binding_remote_branch: String,
    unioned_paths: Vec<String>,
    integrated_paths: Vec<String>,
    conflict_paths: Vec<String>,
}

fn parse_args(args: &[String]) -> Result<RepairOptions, RepairError> {
    let mut options = RepairOptions::default();
    for argument in args {
        match argument.as_str() {
            "-n" | "--preview" => options.preview = true,
            "-p" | "--publish" => options.publish = true,
            _ => {
                return Err(RepairError::Invalid(format!(
                    "unknown repair argument '{argument}'"
                )));
            }
        }
    }
    Ok(options)
}

fn current_branch(repository: &GitRepository) -> String {
    repository
        .info()
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .filter(|name| !name.is_empty())
        .unwrap_or("HEAD")
        .to_owned()
}

fn read_binding(path: &Path, branch: &str) -> Result<(String, String), RepairError> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(("origin".to_owned(), branch.to_owned()));
        }
        Err(error) => {
            return Err(RepairError::Failed(format!(
                "could not read stream state {}: {error}",
                path.display()
            )));
        }
    };
    let value: Value = serde_json::from_str(&contents).map_err(|error| {
        RepairError::Failed(format!(
            "could not parse stream state {}: {error}",
            path.display()
        ))
    })?;
    let root = value.as_object().ok_or_else(|| {
        RepairError::Failed(format!(
            "could not parse stream state {}: expected an object",
            path.display()
        ))
    })?;
    let default_stream = root
        .get("streams")
        .and_then(Value::as_object)
        .and_then(|streams| streams.get("default"))
        .and_then(Value::as_object);
    let remote = default_stream
        .and_then(|stream| stream.get("remote"))
        .and_then(Value::as_str)
        .unwrap_or("origin")
        .to_owned();
    let target = default_stream
        .and_then(|stream| stream.get("remoteBranch"))
        .and_then(Value::as_str)
        .unwrap_or(branch)
        .to_owned();
    Ok((remote, target))
}

fn optional_reference(
    repository: &GitRepository,
    reference: &str,
) -> Result<Option<Oid>, RepairError> {
    match repository.resolve_reference(reference) {
        Ok(reference) => Ok(reference.target),
        Err(error) if is_missing_reference(&error) => Ok(None),
        Err(error) => Err(RepairError::Failed(error.to_string())),
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct IsolatedPreviewFetch {
    repository: GitRepository,
    theirs: Oid,
    _guard: TempDirGuard,
}

fn resolve_isolated_remote_url(repository: &GitRepository, url: &str) -> String {
    if url.contains("://") {
        return url.to_owned();
    }
    let bytes = url.as_bytes();
    let is_windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let is_scp_like = !is_windows_drive
        && url.split_once(':').is_some_and(|(host, _)| {
            !host.is_empty() && !host.contains('/') && !host.contains('\\')
        });
    if is_scp_like || Path::new(url).is_absolute() {
        return url.to_owned();
    }
    let base = repository
        .info()
        .worktree
        .as_deref()
        .unwrap_or(&repository.info().common_git_dir);
    base.join(url).to_string_lossy().replace('\\', "/")
}

/// Fetches the target remote branch into a temporary bare repository linked via
/// `objects/info/alternates` so `sd repair -n` never mutates live tracking refs,
/// `FETCH_HEAD`, objects, or `.sd/` state.
fn fetch_target_isolated(
    repository: &GitRepository,
    remote: &str,
    branch: &str,
) -> Result<Option<IsolatedPreviewFetch>, RepairError> {
    let remotes = repository
        .list_remotes()
        .map_err(|error| RepairError::Failed(error.to_string()))?;
    let Some(remote_entry) = remotes.into_iter().find(|entry| entry.name == remote) else {
        return Ok(None);
    };
    let remote_url = resolve_isolated_remote_url(repository, &remote_entry.fetch_url);

    let temp_dir = std::env::temp_dir().join(format!("soda-repair-preview-{}", Uuid::new_v4()));
    let guard = TempDirGuard(temp_dir.clone());
    let bare = git2::Repository::init_bare(&temp_dir)
        .map_err(|error| RepairError::Failed(format!("isolated preview init failed: {error}")))?;
    let alternates_dir = temp_dir.join("objects").join("info");
    fs::create_dir_all(&alternates_dir).map_err(|error| {
        RepairError::Failed(format!("isolated preview alternates dir failed: {error}"))
    })?;
    let live_objects = repository
        .info()
        .common_git_dir
        .join("objects")
        .to_string_lossy()
        .replace('\\', "/");
    fs::write(
        alternates_dir.join("alternates"),
        format!("{live_objects}\n"),
    )
    .map_err(|error| {
        RepairError::Failed(format!("isolated preview alternates write failed: {error}"))
    })?;
    bare.remote(remote, &remote_url).map_err(|error| {
        RepairError::Failed(format!("isolated preview remote setup failed: {error}"))
    })?;
    drop(bare);

    let isolated = GitRepository::open(&temp_dir)
        .map_err(|error| RepairError::Failed(format!("isolated preview open failed: {error}")))?;
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    if let Err(error) = isolated.fetch_remote(remote, &[refspec.as_str()]) {
        if is_missing_remote_target(&error) {
            return Ok(None);
        }
        return Err(RepairError::Failed(format!(
            "git fetch {remote} {branch} failed: {error}"
        )));
    }
    let Some(theirs) = optional_reference(&isolated, &format!("refs/remotes/{remote}/{branch}"))?
    else {
        return Ok(None);
    };
    Ok(Some(IsolatedPreviewFetch {
        repository: isolated,
        theirs,
        _guard: guard,
    }))
}

fn fetch_target(
    repository: &GitRepository,
    remote: &str,
    branch: &str,
) -> Result<Option<Oid>, RepairError> {
    let remotes = repository
        .list_remotes()
        .map_err(|error| RepairError::Failed(error.to_string()))?;
    if !remotes.iter().any(|entry| entry.name == remote) {
        return Ok(None);
    }

    let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    if let Err(error) = repository.fetch_remote(remote, &[refspec.as_str()]) {
        if is_missing_remote_target(&error) {
            return Ok(None);
        }
        return Err(RepairError::Failed(format!(
            "git fetch {remote} {branch} failed: {error}"
        )));
    }
    optional_reference(repository, &format!("refs/remotes/{remote}/{branch}"))
}

fn is_missing_remote_target(error: &GitRepositoryError) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("could not find remote ref")
        || (text.contains("remote branch") && text.contains("not found"))
}

fn is_missing_reference(error: &GitRepositoryError) -> bool {
    error.to_string().to_ascii_lowercase().contains("not found")
}

fn repair_action(
    repository: &GitRepository,
    ours: Oid,
    theirs: Oid,
) -> Result<RepairAction, RepairError> {
    if theirs == ours {
        return Ok(RepairAction::UpToDate);
    }
    if repository
        .is_ancestor(theirs, ours)
        .map_err(|error| RepairError::Failed(error.to_string()))?
    {
        return Ok(RepairAction::Ahead);
    }
    if repository
        .is_ancestor(ours, theirs)
        .map_err(|error| RepairError::Failed(error.to_string()))?
    {
        return Ok(RepairAction::FastForward);
    }
    Ok(RepairAction::Refuse)
}

fn inspect_detail(
    repository: &GitRepository,
    ours: Oid,
    theirs: Oid,
) -> Result<RepairDetail, RepairError> {
    let merge_base = repository.merge_base(ours, theirs).ok();
    let ahead = repository
        .rev_list_count(theirs, ours)
        .map_err(|error| RepairError::Failed(error.to_string()))?;
    let behind = repository
        .rev_list_count(ours, theirs)
        .map_err(|error| RepairError::Failed(error.to_string()))?;
    let (unioned_paths, integrated_paths, conflict_paths) = match merge_base {
        Some(base) => classify_paths(repository, base, ours, theirs)?,
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    Ok(RepairDetail {
        reason: "default-stream-divergence".to_owned(),
        current: Some(ours.to_string()),
        incoming: Some(theirs.to_string()),
        merge_base: merge_base.map(|value| value.to_string()),
        ahead,
        behind,
        publish_plan: String::new(),
        binding_remote: String::new(),
        binding_remote_branch: String::new(),
        unioned_paths,
        integrated_paths,
        conflict_paths,
    })
}

type PathClassification = (Vec<String>, Vec<String>, Vec<String>);

fn classify_paths(
    repository: &GitRepository,
    base: Oid,
    ours: Oid,
    theirs: Oid,
) -> Result<PathClassification, RepairError> {
    let base_map = tree_map(
        repository
            .list_tree(base)
            .map_err(|error| RepairError::Failed(error.to_string()))?,
    );
    let ours_map = tree_map(
        repository
            .list_tree(ours)
            .map_err(|error| RepairError::Failed(error.to_string()))?,
    );
    let theirs_map = tree_map(
        repository
            .list_tree(theirs)
            .map_err(|error| RepairError::Failed(error.to_string()))?,
    );
    let conflicts = repository
        .merge_commits(base, ours, theirs)
        .map_err(|error| RepairError::Failed(error.to_string()))?
        .conflicts
        .into_iter()
        .map(|conflict| conflict.path)
        .collect::<BTreeSet<_>>();
    let mut all_paths = BTreeSet::new();
    all_paths.extend(base_map.keys().cloned());
    all_paths.extend(ours_map.keys().cloned());
    all_paths.extend(theirs_map.keys().cloned());

    let mut unioned = Vec::new();
    let mut integrated = Vec::new();
    let mut conflict_paths = Vec::new();
    for path in all_paths {
        let base_oid = base_map.get(&path).copied();
        let ours_oid = ours_map.get(&path).copied();
        let theirs_oid = theirs_map.get(&path).copied();
        let changed_ours = ours_oid != base_oid;
        let changed_theirs = theirs_oid != base_oid;
        if !changed_ours {
            if changed_theirs {
                integrated.push(path);
            }
        } else if changed_theirs && ours_oid != theirs_oid {
            if conflicts.contains(&path) {
                conflict_paths.push(path);
            } else {
                unioned.push(path);
            }
        }
    }
    Ok((unioned, integrated, conflict_paths))
}

fn tree_map(entries: Vec<GitTreeEntry>) -> BTreeMap<String, Oid> {
    entries
        .into_iter()
        .map(|entry| (entry.path, entry.oid))
        .collect()
}

fn worktree_is_dirty(repository: &GitRepository) -> Result<bool, RepairError> {
    let dirty = repository
        .worktree_status()
        .map_err(|error| RepairError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| {
            entry.path != ".sd"
                && !entry.path.starts_with(".sd/")
                && !entry.path.starts_with(".sd\\")
        })
        .any(|entry| entry.conflicted || !entry.staged.is_empty() || !entry.worktree.is_empty());
    Ok(dirty)
}

fn publish_plan(publish: bool, action: RepairAction, branch: &str, upstream: &str) -> String {
    match action {
        RepairAction::UpToDate => {
            format!("{branch} already matches {upstream}; no repair or publish is needed.")
        }
        RepairAction::Ahead => {
            if publish {
                format!("Would publish the current local tip of {branch} to {upstream} without a repair transaction.")
            } else {
                format!("{branch} is already ahead of {upstream}; no publish would occur.")
            }
        }
        RepairAction::FastForward => {
            if publish {
                format!("Would fast-forward {branch} to {upstream}; publish is a no-op because the remote already has the incoming tip.")
            } else {
                format!("Would fast-forward {branch} to {upstream} locally.")
            }
        }
        RepairAction::Refuse => {
            if publish {
                "Would record a durable repair transaction. After resolve and verification, 'sd continue' would finalize and publish the repair.".to_owned()
            } else {
                "Would record a durable repair transaction. After resolve and verification, run 'sd continue' to finalize the repair locally.".to_owned()
            }
        }
    }
}

fn branch_safety_plan(branch: &str, expected_branch: &str, detached: bool) -> String {
    if detached {
        format!("Detached HEAD is not the expected repair branch {expected_branch}.")
    } else {
        format!("Local branch {branch} is not the expected repair branch {expected_branch}.")
    }
}

struct RefusedRecordInput<'a> {
    branch: &'a str,
    remote: &'a str,
    target: &'a str,
    upstream: &'a str,
    reason: &'a str,
    current: &'a str,
    incoming: Option<Oid>,
    ahead: usize,
    behind: usize,
    publish_plan: String,
    merge_base: Option<Oid>,
    unioned_paths: Option<Vec<String>>,
    integrated_paths: Option<Vec<String>>,
}

fn refused_record(input: RefusedRecordInput<'_>) -> RepairRecord {
    let RefusedRecordInput {
        branch,
        remote,
        target,
        upstream,
        reason,
        current,
        incoming,
        ahead,
        behind,
        publish_plan,
        merge_base,
        unioned_paths,
        integrated_paths,
    } = input;
    record_with_details(RepairRecordInput {
        status: "refused",
        branch,
        remote,
        target,
        upstream,
        tip: None,
        worktree_updated: false,
        published: false,
        pushed: false,
        detail: &RepairDetail {
            reason: reason.to_owned(),
            current: Some(current.to_owned()),
            incoming: incoming.map(|value| value.to_string()),
            merge_base: merge_base.map(|value| value.to_string()),
            ahead,
            behind,
            publish_plan,
            binding_remote: remote.to_owned(),
            binding_remote_branch: target.to_owned(),
            unioned_paths: unioned_paths.unwrap_or_default(),
            integrated_paths: integrated_paths.unwrap_or_default(),
            conflict_paths: Vec::new(),
        },
    })
}

struct RepairRecordInput<'a> {
    status: &'a str,
    branch: &'a str,
    remote: &'a str,
    target: &'a str,
    upstream: &'a str,
    tip: Option<Oid>,
    worktree_updated: bool,
    published: bool,
    pushed: bool,
    detail: &'a RepairDetail,
}

#[derive(Default)]
struct RepairRecord {
    fields: Map<String, Value>,
}

enum RepairFieldValue {
    Text(String),
    OptionalText(Option<String>),
    Boolean(bool),
    Count(usize),
}

impl From<&str> for RepairFieldValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<&String> for RepairFieldValue {
    fn from(value: &String) -> Self {
        Self::Text(value.clone())
    }
}

impl From<String> for RepairFieldValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<Option<String>> for RepairFieldValue {
    fn from(value: Option<String>) -> Self {
        Self::OptionalText(value)
    }
}

impl From<bool> for RepairFieldValue {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

impl From<usize> for RepairFieldValue {
    fn from(value: usize) -> Self {
        Self::Count(value)
    }
}

fn record_with_details(input: RepairRecordInput<'_>) -> RepairRecord {
    let RepairRecordInput {
        status,
        branch,
        remote,
        target,
        upstream,
        tip,
        worktree_updated,
        published,
        pushed,
        detail,
    } = input;
    let mut record = RepairRecord::default();
    add_field(&mut record, "status", status);
    add_field(&mut record, "branch", branch);
    add_field(&mut record, "remote", remote);
    add_field(&mut record, "branchTarget", target);
    add_field(&mut record, "upstream", upstream);
    if let Some(tip) = tip {
        add_field(&mut record, "tip", tip.to_string());
    }
    add_field(&mut record, "worktreeUpdated", worktree_updated);
    add_field(&mut record, "published", published);
    add_field(&mut record, "pushed", pushed);
    add_field(&mut record, "reason", detail.reason.as_str());
    add_field(&mut record, "current", detail.current.clone());
    add_field(&mut record, "incoming", detail.incoming.clone());
    add_field(&mut record, "mergeBase", detail.merge_base.clone());
    add_field(&mut record, "ahead", detail.ahead);
    add_field(&mut record, "behind", detail.behind);
    add_field(&mut record, "publishPlan", detail.publish_plan.as_str());
    add_field(&mut record, "bindingRemote", &detail.binding_remote);
    add_field(
        &mut record,
        "bindingRemoteBranch",
        &detail.binding_remote_branch,
    );
    for path in &detail.unioned_paths {
        add_field(&mut record, "unionPath", path);
    }
    for path in &detail.integrated_paths {
        add_field(&mut record, "integratedPath", path);
    }
    for path in &detail.conflict_paths {
        add_field(&mut record, "conflictPath", path);
    }
    record
}

fn data(record: RepairRecord) -> Value {
    Value::Array(vec![Value::Object(record.fields)])
}

fn add_field(record: &mut RepairRecord, tag: &str, value: impl Into<RepairFieldValue>) {
    let value = match value.into() {
        RepairFieldValue::Text(value) => Value::String(value),
        RepairFieldValue::OptionalText(value) => value.map(Value::String).unwrap_or(Value::Null),
        RepairFieldValue::Boolean(value) => Value::Bool(value),
        RepairFieldValue::Count(value) => Value::from(value),
    };
    match record.fields.remove(tag) {
        None => {
            record.fields.insert(tag.to_owned(), value);
        }
        Some(existing) => {
            let mut values = match existing {
                Value::Array(values) => values,
                existing => vec![existing],
            };
            values.push(value);
            record.fields.insert(tag.to_owned(), Value::Array(values));
        }
    }
}

fn update_streams(
    path: &Path,
    remote: &str,
    target: &str,
    source_branch: &str,
    observed_tip: &Oid,
    published: bool,
    timestamp: &str,
) -> Result<(), RepairError> {
    let mut value = match fs::read_to_string(path) {
        Ok(contents) => serde_json::from_str(&contents).map_err(|error| {
            RepairError::Failed(format!(
                "could not parse stream state {}: {error}",
                path.display()
            ))
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => {
            return Err(RepairError::Failed(format!(
                "could not read stream state {}: {error}",
                path.display()
            )));
        }
    };
    let root = value.as_object_mut().ok_or_else(|| {
        RepairError::Failed(format!(
            "could not parse stream state {}: expected an object",
            path.display()
        ))
    })?;
    root.entry("schemaVersion").or_insert(json!(4));
    let default_branch = root
        .get("defaultBranch")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("main")
        .to_owned();
    let streams = root
        .entry("streams")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            RepairError::Failed(format!(
                "could not parse stream state {}: streams must be an object",
                path.display()
            ))
        })?;
    let stream = streams
        .entry("default")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            RepairError::Failed(format!(
                "could not parse stream state {}: default stream must be an object",
                path.display()
            ))
        })?;
    stream.entry("name").or_insert_with(|| json!("default"));
    stream
        .entry("createdAt")
        .or_insert_with(|| json!(timestamp));
    stream.insert("remote".to_owned(), json!(remote));
    stream.insert("remoteBranch".to_owned(), json!(target));

    let pr = stream
        .entry("pr")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            RepairError::Failed(format!(
                "could not parse stream state {}: default stream pr must be an object",
                path.display()
            ))
        })?;
    pr.insert(
        "sourceRef".to_owned(),
        json!(format!("refs/heads/{source_branch}")),
    );
    if !pr.contains_key("targetRef") {
        pr.insert(
            "targetRef".to_owned(),
            json!(format!("refs/heads/{default_branch}")),
        );
        pr.insert("targetSource".to_owned(), json!("repo-default"));
    }
    pr.insert(
        "lastSeenRemoteTip".to_owned(),
        json!(observed_tip.to_string()),
    );
    pr.entry("boundAt").or_insert_with(|| json!(timestamp));
    pr.insert("updatedAt".to_owned(), json!(timestamp));
    if published {
        stream.insert("lastPushedTip".to_owned(), json!(observed_tip.to_string()));
    }
    sidecar::write_json_atomic(path, &value).map_err(|error| RepairError::Failed(error.to_string()))
}

fn update_workspace_state(
    paths: &WorkspacePaths,
    worktree: &str,
    head: &Oid,
    timestamp: &str,
) -> Result<(), RepairError> {
    let path = paths.state_path(worktree);
    let fallback = WorkspaceState {
        version: STATE_VERSION,
        last_known_head: None,
        last_reconcile_at: None,
        stale_checkout: None,
    };
    let (mut state, _) = sidecar::read_state_strict(&path, fallback)
        .map_err(|error| RepairError::Failed(error.to_string()))?;
    state.last_known_head = Some(head.to_string());
    state.last_reconcile_at = Some(timestamp.to_owned());
    sidecar::write_state(&path, &state).map_err(|error| RepairError::Failed(error.to_string()))
}

fn worktree_name(repository: &GitRepository) -> String {
    if repository.info().git_dir == repository.info().common_git_dir {
        return "main".to_owned();
    }
    repository
        .info()
        .git_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("main")
        .to_owned()
}

fn timestamp_now() -> Result<String, RepairError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| RepairError::Failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

#[cfg(test)]
mod tests {
    use super::run;
    use git2::{Repository, Signature};
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};
    use uuid::Uuid;

    fn test_repository() -> Result<(PathBuf, git2::Oid), String> {
        let root = std::env::temp_dir().join(format!("soda-repair-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        let repository = Repository::init(&root).map_err(|error| error.to_string())?;
        repository
            .set_head("refs/heads/main")
            .map_err(|error| error.to_string())?;
        fs::write(root.join("tracked.txt"), "tracked\n").map_err(|error| error.to_string())?;
        let mut index = repository.index().map_err(|error| error.to_string())?;
        index
            .add_path(Path::new("tracked.txt"))
            .map_err(|error| error.to_string())?;
        let tree_id = index.write_tree().map_err(|error| error.to_string())?;
        let tree = repository
            .find_tree(tree_id)
            .map_err(|error| error.to_string())?;
        let signature =
            Signature::now("Soda Test", "soda@example.test").map_err(|error| error.to_string())?;
        let commit = repository
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .map_err(|error| error.to_string())?;
        drop(tree);
        drop(index);
        drop(repository);
        Ok((root, commit))
    }

    fn cleanup(root: &Path) -> Result<(), String> {
        fs::remove_dir_all(root).map_err(|error| error.to_string())
    }

    #[test]
    fn repair_preview_with_no_remote_returns_record() -> Result<(), String> {
        let (root, commit) = test_repository()?;
        let result = run(&[String::from("-n")], &root).map_err(|error| format!("{error:?}"))?;
        let records = result
            .as_array()
            .ok_or_else(|| "repair data was not an array".to_owned())?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["status"], Value::String("preview".to_owned()));
        assert_eq!(records[0]["branch"], Value::String("main".to_owned()));
        assert_eq!(records[0]["remote"], Value::String("origin".to_owned()));
        assert_eq!(records[0]["current"], Value::String(commit.to_string()));
        cleanup(&root)?;
        Ok(())
    }

    #[test]
    fn repair_invalid_arguments_are_invalid() -> Result<(), String> {
        let error = match run(&[String::from("--unexpected")], Path::new(".")) {
            Ok(_) => return Err("invalid repair argument unexpectedly succeeded".to_owned()),
            Err(error) => error,
        };
        assert!(matches!(error, super::RepairError::Invalid(_)));
        Ok(())
    }

    #[test]
    fn repair_execute_refuses_dirty_worktree() -> Result<(), String> {
        let (root, _) = test_repository()?;
        let remote_root = root.with_file_name(format!("soda-repair-remote-{}", Uuid::new_v4()));
        let remote = Repository::init_bare(&remote_root).map_err(|error| error.to_string())?;
        drop(remote);
        let repository = Repository::open(&root).map_err(|error| error.to_string())?;
        let remote_path = remote_root
            .to_str()
            .ok_or_else(|| "remote path is not valid UTF-8".to_owned())?;
        repository
            .remote("origin", remote_path)
            .map_err(|error| error.to_string())?;
        let mut origin = repository
            .find_remote("origin")
            .map_err(|error| error.to_string())?;
        origin
            .push(&["refs/heads/main:refs/heads/main"], None)
            .map_err(|error| error.to_string())?;
        drop(origin);
        drop(repository);
        fs::write(root.join("dirty.txt"), "dirty\n").map_err(|error| error.to_string())?;

        let result = run(&[], &root).map_err(|error| format!("{error:?}"))?;
        let records = result
            .as_array()
            .ok_or_else(|| "repair data was not an array".to_owned())?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["status"], Value::String("refused".to_owned()));
        assert_eq!(
            records[0]["reason"],
            Value::String("default-stream-divergence".to_owned())
        );
        assert_eq!(records[0]["worktreeUpdated"], Value::Bool(false));
        cleanup(&root)?;
        cleanup(&remote_root)?;
        Ok(())
    }

    #[test]
    fn repair_refuses_divergent_remote_rewrite_instead_of_hard_reset() -> Result<(), String> {
        let (root, base_commit) = test_repository()?;
        let remote_root = root.with_file_name(format!("soda-repair-rewrite-{}", Uuid::new_v4()));
        let _remote = Repository::init_bare(&remote_root).map_err(|error| error.to_string())?;
        let remote_path = remote_root
            .to_str()
            .ok_or_else(|| "remote path is not valid UTF-8".to_owned())?;

        // Build base -> local_a -> prev_remote_b on `main`, push `prev_remote_b` to origin/main,
        // then move local `main` back to `local_a` so `ours` is an ancestor of `previous_remote_tip`.
        let repository = Repository::open(&root).map_err(|error| error.to_string())?;
        repository
            .remote("origin", remote_path)
            .map_err(|error| error.to_string())?;
        let signature =
            Signature::now("Soda Test", "soda@example.test").map_err(|error| error.to_string())?;

        fs::write(root.join("local_a.txt"), "local work\n").map_err(|error| error.to_string())?;
        let mut index = repository.index().map_err(|error| error.to_string())?;
        index
            .add_path(Path::new("tracked.txt"))
            .map_err(|error| error.to_string())?;
        index
            .add_path(Path::new("local_a.txt"))
            .map_err(|error| error.to_string())?;
        index.write().map_err(|error| error.to_string())?;
        let tree_a = repository
            .find_tree(index.write_tree().map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        let base = repository
            .find_commit(base_commit)
            .map_err(|error| error.to_string())?;
        let local_a = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "local_a",
                &tree_a,
                &[&base],
            )
            .map_err(|error| error.to_string())?;

        fs::write(root.join("prev_b.txt"), "previous remote\n")
            .map_err(|error| error.to_string())?;
        index
            .add_path(Path::new("prev_b.txt"))
            .map_err(|error| error.to_string())?;
        index.write().map_err(|error| error.to_string())?;
        let tree_b = repository
            .find_tree(index.write_tree().map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        let commit_a = repository
            .find_commit(local_a)
            .map_err(|error| error.to_string())?;
        let _prev_b = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "prev_remote_b",
                &tree_b,
                &[&commit_a],
            )
            .map_err(|error| error.to_string())?;

        {
            let mut origin = repository
                .find_remote("origin")
                .map_err(|error| error.to_string())?;
            origin
                .push(&["refs/heads/main:refs/heads/main"], None)
                .map_err(|error| error.to_string())?;
            origin
                .fetch(&["refs/heads/main:refs/remotes/origin/main"], None, None)
                .map_err(|error| error.to_string())?;
        }

        // Now force-push a divergent commit `rewritten_c` (parent = base, NOT local_a) onto origin/main.
        let rewritten_c = {
            let blob_id = repository
                .blob(b"rewritten remote\n")
                .map_err(|error| error.to_string())?;
            let mut builder = repository
                .treebuilder(None)
                .map_err(|error| error.to_string())?;
            builder
                .insert("rewritten.txt", blob_id, 0o100644)
                .map_err(|error| error.to_string())?;
            let tree_c_id = builder.write().map_err(|error| error.to_string())?;
            let tree_c = repository
                .find_tree(tree_c_id)
                .map_err(|error| error.to_string())?;
            repository
                .commit(
                    Some("refs/heads/rewrite-tmp"),
                    &signature,
                    &signature,
                    "rewritten_c",
                    &tree_c,
                    &[&base],
                )
                .map_err(|error| error.to_string())?
        };
        {
            let mut origin = repository
                .find_remote("origin")
                .map_err(|error| error.to_string())?;
            origin
                .push(&["+refs/heads/rewrite-tmp:refs/heads/main"], None)
                .map_err(|error| error.to_string())?;
        }
        repository
            .find_reference("refs/heads/rewrite-tmp")
            .map_err(|error| error.to_string())?
            .delete()
            .map_err(|error| error.to_string())?;

        // Reset local `main` back to `local_a` and keep `refs/remotes/origin/main` at `prev_b`
        // (as when a teammate force-pushed `rewritten_c` remotely after our last fetch).
        repository
            .reference(
                "refs/remotes/origin/main",
                _prev_b,
                true,
                "restore previous remote tip",
            )
            .map_err(|error| error.to_string())?;
        let obj_a = repository
            .find_object(local_a, None)
            .map_err(|error| error.to_string())?;
        repository
            .reset(&obj_a, git2::ResetType::Hard, None)
            .map_err(|error| error.to_string())?;
        drop(obj_a);
        drop(commit_a);
        drop(tree_b);
        drop(tree_a);
        drop(base);
        drop(index);
        drop(repository);

        let result = run(&[], &root).map_err(|error| format!("{error:?}"))?;
        let records = result
            .as_array()
            .ok_or_else(|| "repair data was not an array".to_owned())?;
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0]["incoming"],
            Value::String(rewritten_c.to_string()),
            "repair must see rewritten remote tip: {records:?}"
        );
        assert_eq!(records[0]["status"], Value::String("refused".to_owned()));
        assert_eq!(records[0]["worktreeUpdated"], Value::Bool(false));

        let reopened = Repository::open(&root).map_err(|error| error.to_string())?;
        let head_after = reopened
            .head()
            .map_err(|error| error.to_string())?
            .target()
            .ok_or_else(|| "HEAD missing after repair".to_owned())?;
        assert_eq!(
            head_after, local_a,
            "divergent remote rewrite must not hard-reset local commit {local_a} to {rewritten_c}"
        );
        assert!(root.join("local_a.txt").is_file());
        drop(reopened);

        cleanup(&root)?;
        cleanup(&remote_root)?;
        Ok(())
    }

    #[test]
    fn repair_preview_leaves_tracking_ref_fetch_head_index_and_sd_unchanged() -> Result<(), String>
    {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-repair-preview-readonly-{id}"));
        let remote_root =
            std::env::temp_dir().join(format!("soda-repair-preview-readonly-remote-{id}"));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&remote_root);

        let remote = Repository::init_bare(&remote_root).map_err(|error| error.to_string())?;
        drop(remote);

        let repository = Repository::init(&root).map_err(|error| error.to_string())?;
        repository
            .set_head("refs/heads/main")
            .map_err(|error| error.to_string())?;
        let signature =
            Signature::now("Repair Test", "repair@example.invalid").map_err(|e| e.to_string())?;
        fs::write(root.join("base.txt"), b"base\n").map_err(|e| e.to_string())?;
        let mut index = repository.index().map_err(|e| e.to_string())?;
        index
            .add_path(Path::new("base.txt"))
            .map_err(|e| e.to_string())?;
        let base_tree_id = index.write_tree().map_err(|e| e.to_string())?;
        index.write().map_err(|e| e.to_string())?;
        let base_tree = repository
            .find_tree(base_tree_id)
            .map_err(|e| e.to_string())?;
        let base_oid = repository
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "base",
                &base_tree,
                &[],
            )
            .map_err(|e| e.to_string())?;
        let base_commit = repository
            .find_commit(base_oid)
            .map_err(|e| e.to_string())?;
        let remote_url = remote_root.to_string_lossy().replace('\\', "/");
        repository
            .remote("origin", &remote_url)
            .map_err(|e| e.to_string())?;
        {
            let mut origin = repository
                .find_remote("origin")
                .map_err(|e| e.to_string())?;
            origin
                .push(&["refs/heads/main:refs/heads/main"], None)
                .map_err(|e| e.to_string())?;
        }
        repository
            .reference(
                "refs/remotes/origin/main",
                base_oid,
                true,
                "seed stale remote tracking ref",
            )
            .map_err(|e| e.to_string())?;

        // Push a newer commit to origin without updating local `refs/remotes/origin/main`.
        fs::write(root.join("remote_new.txt"), b"incoming\n").map_err(|e| e.to_string())?;
        index
            .add_path(Path::new("remote_new.txt"))
            .map_err(|e| e.to_string())?;
        let incoming_tree_id = index.write_tree().map_err(|e| e.to_string())?;
        let incoming_tree = repository
            .find_tree(incoming_tree_id)
            .map_err(|e| e.to_string())?;
        let incoming_oid = repository
            .commit(
                Some("refs/heads/push-tmp"),
                &signature,
                &signature,
                "incoming",
                &incoming_tree,
                &[&base_commit],
            )
            .map_err(|e| e.to_string())?;
        {
            let mut origin = repository
                .find_remote("origin")
                .map_err(|e| e.to_string())?;
            origin
                .push(&["+refs/heads/push-tmp:refs/heads/main"], None)
                .map_err(|e| e.to_string())?;
        }
        repository
            .find_reference("refs/heads/push-tmp")
            .map_err(|e| e.to_string())?
            .delete()
            .map_err(|e| e.to_string())?;
        let base_obj = repository
            .find_object(base_oid, None)
            .map_err(|e| e.to_string())?;
        repository
            .reset(&base_obj, git2::ResetType::Hard, None)
            .map_err(|e| e.to_string())?;
        let _ = fs::remove_file(root.join(".git").join("FETCH_HEAD"));
        drop(base_obj);
        drop(incoming_tree);
        drop(base_commit);
        drop(base_tree);
        drop(index);
        drop(repository);

        crate::workspace_init::initialize_workspace(&root, "2026-11-30T00:00:00Z")
            .map_err(|e| e.to_string())?;
        crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &root)
            .map_err(|e| e.to_string())?;

        let tracking_ref_path = root
            .join(".git")
            .join("refs")
            .join("remotes")
            .join("origin")
            .join("main");
        let tracking_before = fs::read(&tracking_ref_path).map_err(|e| e.to_string())?;
        let index_before = fs::read(root.join(".git").join("index")).map_err(|e| e.to_string())?;
        let streams_before =
            fs::read(root.join(".sd").join("streams.json")).map_err(|e| e.to_string())?;
        assert!(!root.join(".git").join("FETCH_HEAD").exists());

        let result = run(&["-n".to_owned()], &root).map_err(|e| format!("{e:?}"))?;
        let records = result
            .as_array()
            .ok_or_else(|| "repair -n data was not an array".to_owned())?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["status"], Value::String("preview".to_owned()));
        assert_eq!(
            records[0]["incoming"],
            Value::String(incoming_oid.to_string()),
            "repair -n must inspect remote tip without mutating live tracking ref"
        );

        assert_eq!(
            fs::read(&tracking_ref_path).map_err(|e| e.to_string())?,
            tracking_before,
            "repair -n must not mutate refs/remotes/origin/main"
        );
        assert!(
            !root.join(".git").join("FETCH_HEAD").exists(),
            "repair -n must not write .git/FETCH_HEAD"
        );
        assert_eq!(
            fs::read(root.join(".git").join("index")).map_err(|e| e.to_string())?,
            index_before,
            "repair -n must not mutate .git/index"
        );
        assert_eq!(
            fs::read(root.join(".sd").join("streams.json")).map_err(|e| e.to_string())?,
            streams_before,
            "repair -n must not mutate .sd/streams.json"
        );

        cleanup(&root)?;
        cleanup(&remote_root)?;
        Ok(())
    }
}
