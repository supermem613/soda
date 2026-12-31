use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{MergeFileInput, Oid, Reference};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::IntegrationMode;
use crate::conflicts::{self, SideRef};
use crate::git_engine::{
    ChangeKind, GitFileMode, GitRepository, GitRepositoryError, PublicationEndpoint,
};
use crate::journal::JournalLifecycleHook;
use crate::merge::{self, MergeTransaction};
use crate::sidecar;
use crate::sidecar::PendingState;
use crate::stream::{self, DEFAULT_STREAM};
use crate::workspace_init::{
    cli_workspace_from_repository, cli_workspace_from_repository_with_transaction_barrier,
    WorkspaceContext, WorkspaceInitError,
};
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum RemoteSyncError {
    Invalid(String),
    Failed(String),
    Publication(&'static str, String),
    /// A rebase pull that would lose or rewrite something. The value explains the reason.
    Rebase(String, Value, &'static str),
    SidequestsDisabled,
}

impl fmt::Display for RemoteSyncError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message)
            | Self::Failed(message)
            | Self::Publication(_, message)
            | Self::Rebase(message, ..) => formatter.write_str(message),
            Self::SidequestsDisabled => {
                formatter.write_str(crate::config::SIDEQUEST_DISABLED_MESSAGE)
            }
        }
    }
}

impl std::error::Error for RemoteSyncError {}

impl From<GitRepositoryError> for RemoteSyncError {
    fn from(error: GitRepositoryError) -> Self {
        git_error(error)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Operation {
    Pull,
    Push,
    Sync,
}

#[derive(Clone, Debug, Default)]
struct PullOptions {
    remote: Option<String>,
    preview: bool,
    force: bool,
    fetch_only: bool,
    branch: Option<String>,
    /// `-M`. Without it, the default stream reads `pull.integrationMode`.
    mode: Option<IntegrationMode>,
    /// True if `sd sync` runs this pull. The user then repeats `sd sync` after a refusal.
    sync: bool,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum ExpectedTip {
    Absent,
    Commit(Oid),
}

impl ExpectedTip {
    fn oid(self) -> Oid {
        match self {
            Self::Absent => Oid::ZERO_SHA1,
            Self::Commit(oid) => oid,
        }
    }
}

#[derive(Debug, Default)]
struct PushOptions {
    remote: Option<String>,
    preview: bool,
    force: bool,
    branch: Option<String>,
    target: Option<String>,
    expected_tip: Option<ExpectedTip>,
    expected_source: Option<Oid>,
    expected_binding: Option<String>,
    expected_endpoint: Option<String>,
}

#[derive(Debug, Default)]
struct SyncOptions {
    remote: Option<String>,
    preview: bool,
    force: bool,
    mode: Option<IntegrationMode>,
}

#[derive(Debug, Clone)]
struct StreamTarget {
    stream: String,
    remote: String,
    branch: String,
    target_ref: String,
    source_ref: String,
    ours: Oid,
    last_pushed_tip: Option<Oid>,
    lease_allowed: bool,
}

// Unlike a sync target, a publication can be inspected before the first commit.
struct PublicationTarget {
    remote: String,
    branch: String,
    head: Option<Oid>,
}

impl From<StreamTarget> for PublicationTarget {
    fn from(target: StreamTarget) -> Self {
        Self {
            remote: target.remote,
            branch: target.branch,
            head: Some(target.ours),
        }
    }
}

fn bound_target(
    context: &WorkspaceContext,
    timestamp: &str,
    expected: Option<(&str, &str)>,
) -> Result<PublicationTarget, RemoteSyncError> {
    let binding = stream::read_binding(context, timestamp, false)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    let unbound = || RemoteSyncError::Publication("unbound", "no publication binding".to_owned());
    let remote = binding
        .remote
        .filter(|s| !s.is_empty())
        .ok_or_else(unbound)?;
    let branch = binding
        .remote_branch
        .filter(|s| !s.is_empty())
        .ok_or_else(unbound)?;
    validate_branch(&branch)?;
    if let Some((expected_remote, expected_branch)) = expected {
        if expected_remote != remote || expected_branch != branch {
            return Err(RemoteSyncError::Publication(
                "refused",
                format!(
                    "push binding mismatch: expected {expected_remote}/{expected_branch}, actual {remote}/{branch}"
                ),
            ));
        }
    }
    if binding.name == DEFAULT_STREAM && context.repository.info().head_name.is_none() {
        return Err(RemoteSyncError::Publication(
            "refused",
            "remote sync requires a branch checkout".to_owned(),
        ));
    }
    Ok(PublicationTarget {
        remote,
        branch,
        head: context.repository.optional_head_commit()?,
    })
}

#[derive(Clone)]
struct CarriedWorktreeFile {
    path: String,
    cls: Vec<String>,
    base: Option<Vec<u8>>,
    ours: Option<Vec<u8>>,
    base_mode: GitFileMode,
    ours_mode: GitFileMode,
}

struct CarriedFileResult {
    path: String,
    bytes: Option<Vec<u8>>,
    mode: Option<i32>,
}

struct LocalRebase<'a> {
    binding: &'a stream::StreamBinding,
    branch: &'a str,
    remote: &'a str,
    stream_ref: &'a str,
    old_head: Oid,
    base: Oid,
    action: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PulledCommit {
    sha: String,
    subject: String,
}

#[derive(Debug)]
struct Outcome {
    status: String,
    stream: String,
    remote: String,
    branch: String,
    target_ref: String,
    previous_tip: Oid,
    ours: Oid,
    theirs: Option<Oid>,
    ahead: usize,
    behind: usize,
    pulled: usize,
    pushed: usize,
    conflicts: usize,
    commits: Vec<PulledCommit>,
    files_changed: usize,
    action: Option<String>,
    /// How a pull joins two histories that both have new commits.
    integration: Option<Integration>,
}

fn commits_value(commits: &[PulledCommit]) -> Value {
    Value::Array(
        commits
            .iter()
            .map(|commit| {
                json!({
                    "sha": commit.sha,
                    "subject": commit.subject,
                })
            })
            .collect(),
    )
}

fn incoming_commits(
    repository: &GitRepository,
    ours: Oid,
    theirs: Oid,
) -> Result<Vec<PulledCommit>, RemoteSyncError> {
    let commits = repository
        .list_commits_between(ours, theirs)
        .map_err(git_error)?;
    Ok(commits
        .into_iter()
        .map(|commit| PulledCommit {
            sha: commit.oid.to_string(),
            subject: commit.summary,
        })
        .collect())
}

fn incoming_files_changed(
    repository: &GitRepository,
    ours: Oid,
    theirs: Oid,
) -> Result<usize, RemoteSyncError> {
    let _sample = crate::perf::sample("sync:incoming-files");
    if ours == theirs || repository.is_ancestor(theirs, ours).map_err(git_error)? {
        return Ok(0);
    }
    let base = match repository.merge_base(ours, theirs) {
        Ok(base) => base,
        Err(_) => ours,
    };
    Ok(repository
        .diff_commits(base, theirs)
        .map_err(git_error)?
        .len())
}

impl Outcome {
    fn pull_value(&self, fetch_only: bool) -> Value {
        if fetch_only {
            let mut value = json!({
                "status": if self.theirs.is_some() { "fetched" } else { "up-to-date" },
                "remote": self.remote,
                "upstream": format!("{}/{}", self.remote, self.branch),
                "commit": self.ours.to_string(),
                "ahead": self.ahead,
                "behind": self.behind,
                "commits": commits_value(&self.commits),
                "filesChanged": self.files_changed,
                "worktreeUpdated": false,
                "published": false,
            });
            if self.action.as_deref() != Some("no-remote") {
                value["fetched"] = json!(self.theirs.map(|tip| tip.to_string()));
            }
            return Value::Array(vec![value]);
        }
        if self.stream == DEFAULT_STREAM && self.status == "fast-forward" {
            // This path performs one CAS/checkout and does not construct a merge plan.
            let mut value = json!({
                "status": self.status,
                "branch": self.branch,
                "remote": self.remote,
                "upstream": format!("{}/{}", self.remote, self.branch),
                "previousTip": self.previous_tip.to_string(),
                "commit": self.ours.to_string(),
                "ahead": self.ahead,
                "behind": self.behind,
                "worktree": true,
                "attempts": 1,
                "unioned": 0,
                "combined": 0,
                "pulled": self.pulled,
                "commits": commits_value(&self.commits),
                "filesChanged": self.files_changed,
            });
            if let Some(theirs) = self.theirs {
                value["remoteTip"] = json!(theirs.to_string());
            }
            return Value::Array(vec![value]);
        }
        let mut value = self.value();
        value[0]["previousTip"] = json!(self.previous_tip.to_string());
        value[0]["pulled"] = json!(self.pulled);
        value[0]["commits"] = commits_value(&self.commits);
        value[0]["filesChanged"] = json!(self.files_changed);
        if let Some(integration) = &self.integration {
            integration.add_result(&mut value[0]);
        }
        value
    }

    fn pull_preview_value(&self, status: &str) -> Value {
        let mut value = json!({
            "status": status,
            "branch": self.branch,
            "upstream": format!("{}/{}", self.remote, self.branch),
            "commit": self.ours.to_string(),
            "ahead": self.ahead,
            "behind": self.behind,
            "commits": commits_value(&self.commits),
            "filesChanged": self.files_changed,
        });
        if let Some(theirs) = self.theirs {
            value["remoteTip"] = json!(theirs.to_string());
        }
        if let Some(integration) = &self.integration {
            integration.add_preview(&mut value);
        }
        Value::Array(vec![value])
    }

    fn push_value(&self) -> Value {
        if self.stream != DEFAULT_STREAM && self.status == "published" {
            let mut value = json!({
                "status": self.status,
                "stream": self.stream,
                "branch": self.branch,
                "remote": self.remote,
                "upstream": format!("{}/{}", self.remote, self.branch),
                "commit": self.ours.to_string(),
                "remoteTip": self.ours.to_string(),
                "ahead": self.ahead,
                "behind": self.behind,
                "pushed": self.pushed,
                "commits": commits_value(&self.commits),
                "filesChanged": self.files_changed,
            });
            if let Some(previous_remote) = self.theirs {
                value["previousTip"] = json!(previous_remote.to_string());
            }
            return Value::Array(vec![value]);
        }
        let mut value = self.value();
        if let Some(previous_remote) = self.theirs {
            value[0]["previousTip"] = json!(previous_remote.to_string());
        }
        value[0]["remoteTip"] = json!(self.ours.to_string());
        value[0]["pushed"] = json!(self.pushed);
        value[0]["commits"] = commits_value(&self.commits);
        value[0]["filesChanged"] = json!(self.files_changed);
        value
    }

    fn value(&self) -> Value {
        let mut value = json!({
            "status": self.status,
            "stream": self.stream,
            "remote": self.remote,
            "branch": self.branch,
            "targetRef": self.target_ref,
            "upstream": format!("{}/{}", self.remote, self.branch),
            "commit": self.ours.to_string(),
            "ahead": self.ahead,
            "behind": self.behind,
            "conflicts": self.conflicts,
        });
        if let Some(theirs) = self.theirs {
            value["remoteTip"] = json!(theirs.to_string());
        }
        if let Some(action) = &self.action {
            value["action"] = json!(action);
        }
        Value::Array(vec![value])
    }

    fn push_preview_value(&self, status: &str) -> Value {
        let mut value = json!({
            "status": status,
            "branch": self.branch,
            "upstream": format!("{}/{}", self.remote, self.branch),
            "commit": self.ours.to_string(),
            "ahead": self.ahead,
            "behind": self.behind,
            "commits": commits_value(&self.commits),
            "filesChanged": self.files_changed,
        });
        if let Some(theirs) = self.theirs {
            value["remoteTip"] = json!(theirs.to_string());
        }
        Value::Array(vec![value])
    }
}

pub fn run(
    command: &str,
    args: &[String],
    requested_root: &Path,
) -> Result<Value, RemoteSyncError> {
    let mut hook_journal = Vec::new();
    run_with_hook_journal(command, args, requested_root, &mut hook_journal)
}

pub fn run_with_hook_journal(
    command: &str,
    args: &[String],
    requested_root: &Path,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, RemoteSyncError> {
    run_with_hook_journal_with_repository(command, args, requested_root, hook_journal, None, false)
}

pub(crate) fn run_with_hook_journal_with_repository(
    command: &str,
    args: &[String],
    requested_root: &Path,
    hook_journal: &mut Vec<JournalLifecycleHook>,
    mut provided_repository: Option<GitRepository>,
    enforce_transaction_barrier: bool,
) -> Result<Value, RemoteSyncError> {
    run_with_hook_journal_with_repository_slot(
        command,
        args,
        requested_root,
        hook_journal,
        &mut provided_repository,
        enforce_transaction_barrier,
    )
}

pub(crate) fn run_with_hook_journal_with_repository_slot(
    command: &str,
    args: &[String],
    requested_root: &Path,
    hook_journal: &mut Vec<JournalLifecycleHook>,
    repository_slot: &mut Option<GitRepository>,
    enforce_transaction_barrier: bool,
) -> Result<Value, RemoteSyncError> {
    let operation = match command {
        "pull" => Operation::Pull,
        "push" => Operation::Push,
        "sync" => Operation::Sync,
        other => {
            return Err(RemoteSyncError::Invalid(format!(
                "unsupported remote command '{other}'"
            )))
        }
    };
    let repository = match repository_slot.take() {
        Some(repository) => repository,
        None => GitRepository::discover(requested_root).map_err(|error| {
            RemoteSyncError::Failed(WorkspaceInitError::Discovery(error).to_string())
        })?,
    };
    if matches!(operation, Operation::Pull | Operation::Sync) {
        crate::snapshot::assert_native_ownership_for_repository(&repository)
            .map_err(RemoteSyncError::Failed)?;
    }
    crate::progress::phase("Inspecting workspace");
    let timestamp = timestamp_now()?;
    let context = if enforce_transaction_barrier {
        cli_workspace_from_repository_with_transaction_barrier(repository, timestamp.clone())
    } else {
        cli_workspace_from_repository(repository, timestamp.clone())
    }
    .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if matches!(operation, Operation::Push | Operation::Sync) {
        if let Err(error) =
            crate::config::require_push_allowed(&context.repository.info().common_git_dir)
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))
        {
            *repository_slot = Some(context.repository);
            return Err(error);
        }
    }
    let result = match operation {
        Operation::Pull => run_pull(&context, &timestamp, parse_pull(args)?),
        Operation::Push => run_push(&context, &timestamp, parse_push(args)?, None, hook_journal),
        Operation::Sync => run_sync(&context, &timestamp, parse_sync(args)?, hook_journal),
    };
    *repository_slot = Some(context.repository);
    result
}

fn run_pull(
    context: &WorkspaceContext,
    timestamp: &str,
    options: PullOptions,
) -> Result<Value, RemoteSyncError> {
    let _sample = crate::perf::sample("sync:pull");
    rebase::check_requested_mode(context, timestamp, &options)?;
    if options.force && !options.fetch_only {
        return force_pull(context, timestamp, &options);
    }
    pull_core(context, timestamp, &options).map(|(outcome, _)| {
        if options.preview {
            let status = match outcome.action.as_deref() {
                Some("up-to-date") => "up-to-date",
                Some("missing") => "preview",
                _ => outcome.status.as_str(),
            };
            outcome.pull_preview_value(status)
        } else {
            outcome.pull_value(options.fetch_only)
        }
    })
}

fn run_push(
    context: &WorkspaceContext,
    timestamp: &str,
    options: PushOptions,
    prefetched: Option<&PrefetchedRemoteTip>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, RemoteSyncError> {
    let _sample = crate::perf::sample("sync:push");
    push_core(context, timestamp, &options, prefetched, hook_journal).map(|(outcome, endpoint)| {
        let mut result = if options.preview {
            let mut value = outcome.push_preview_value(&outcome.status);
            if options.force {
                value[0]["action"] = json!(outcome.action);
            }
            value
        } else {
            outcome.push_value()
        };
        result[0]["pushEndpoint"] = json!(display_endpoint(&endpoint.url));
        result[0]["pushEndpointId"] = json!(endpoint.id);
        result
    })
}

struct ForcePullSummary<'a> {
    ahead: usize,
    behind: usize,
    commits: &'a [PulledCommit],
    files_changed: usize,
}

fn force_pull(
    context: &WorkspaceContext,
    timestamp: &str,
    options: &PullOptions,
) -> Result<Value, RemoteSyncError> {
    let binding = stream::current_binding(context, timestamp)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if binding.remote.is_none() || binding.remote_branch.is_none() {
        return Err(RemoteSyncError::Failed(
            "force pull requires a bound stream; run sd stream bind <remote>/<branch> first"
                .to_owned(),
        ));
    }
    if options.branch.is_some()
        || options
            .remote
            .as_ref()
            .is_some_and(|remote| Some(remote) != binding.remote.as_ref())
    {
        return Err(RemoteSyncError::Invalid(
            "force pull uses the bound remote branch; use sd stream bind to change it".to_owned(),
        ));
    }
    ensure_no_pending_merge(context, options.preview)?;
    stream::submit_target(context, timestamp)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if context.repository.info().state != crate::git_engine::RepositoryState::Clean {
        return Err(RemoteSyncError::Failed(
            "a repository operation blocks force pull".to_owned(),
        ));
    }
    let target = resolve_target(context, timestamp, None, None, false, true)?;
    let theirs =
        fetch_branch(&context.repository, &target.remote, &target.branch)?.ok_or_else(|| {
            RemoteSyncError::Failed(format!(
                "remote branch {}/{} does not exist",
                target.remote, target.branch
            ))
        })?;
    context
        .repository
        .check_ignored_checkout_collisions(theirs)
        .map_err(git_error)?;
    let (ahead, behind) = context
        .repository
        .ahead_behind(target.ours, theirs)
        .map_err(git_error)?;
    let commits = incoming_commits(&context.repository, target.ours, theirs)?;
    let files_changed = context
        .repository
        .diff_commits(target.ours, theirs)
        .map_err(git_error)?
        .len();
    if options.preview {
        return Ok(json!([{
            "status": "preview",
            "action": "replace",
            "stream": target.stream,
            "remote": target.remote,
            "branch": target.branch,
            "tip": target.ours.to_string(),
            "commit": target.ours.to_string(),
            "remoteTip": theirs.to_string(),
            "ahead": ahead,
            "behind": behind,
            "commits": commits_value(&commits),
            "filesChanged": files_changed,
        }]));
    }
    crate::locks::run_guarded(
        context.store.lock_path(),
        crate::locks::LockOptions::default(),
        || {
            force_pull_locked(
                context,
                timestamp,
                &target,
                theirs,
                ForcePullSummary {
                    ahead,
                    behind,
                    commits: &commits,
                    files_changed,
                },
            )
            .map_err(|error| error.to_string())
        },
    )
    .map_err(|error| RemoteSyncError::Failed(error.to_string()))
}

fn force_pull_locked(
    context: &WorkspaceContext,
    timestamp: &str,
    target: &StreamTarget,
    theirs: Oid,
    summary: ForcePullSummary<'_>,
) -> Result<Value, RemoteSyncError> {
    crate::snapshot::assert_workspace_ownership_supported(&context.store.workspace_root())
        .map_err(RemoteSyncError::Failed)?;
    let id = Uuid::new_v4().to_string();
    let head_ref = format!("refs/sd/recovery/force-pull/{id}/head");
    let stash_ref = format!("refs/sd/recovery/force-pull/{id}/stash");
    crate::progress::phase("Backing up local work");
    let backup = crate::recovery::backup_force_pull(context, &id, &head_ref, &stash_ref, theirs)
        .map_err(|error| RemoteSyncError::Failed(format!("force-pull backup failed: {error}")))?;
    let repository = &context.repository;
    repository
        .update_reference_no_deref(&head_ref, target.ours, None)
        .map_err(git_error)?;
    let mut backup_complete = false;
    let result = (|| {
        if repository.head_commit().map_err(git_error)? != target.ours {
            return Err(RemoteSyncError::Failed(
                "HEAD changed before force pull".to_owned(),
            ));
        }
        if let Some(stash) = repository
            .save_recovery_stash(&format!("sd pull -f backup {id}"))
            .map_err(git_error)?
        {
            repository
                .update_reference_no_deref(&stash_ref, stash, None)
                .map_err(git_error)?;
        }
        if !repository
            .changes_blocking_update(Some(theirs))
            .map_err(git_error)?
            .is_empty()
        {
            return Err(RemoteSyncError::Failed(
                "local work remains after backup; force pull stopped before replacement".to_owned(),
            ));
        }
        backup_complete = true;
        update_target(context, timestamp, target, theirs)?;
        let mut pending = context
            .store
            .read(timestamp.to_owned())
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        for changelist in pending.changelists.values_mut() {
            changelist.files.clear();
        }
        pending.chunk_ownership = None;
        context
            .store
            .write_pending_state(&pending)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        Ok(json!([{
            "status": "replaced",
            "stream": target.stream,
            "remote": target.remote,
            "branch": target.branch,
            "previousTip": target.ours.to_string(),
            "commit": theirs.to_string(),
            "remoteTip": theirs.to_string(),
            "ahead": summary.ahead,
            "behind": summary.behind,
            "pulled": summary.behind,
            "commits": commits_value(summary.commits),
            "filesChanged": summary.files_changed,
            "backup": backup,
            "recoveryHead": head_ref,
            "recoveryStash": stash_ref,
            "recoveryCommand": format!("sd recovery import -i \"{}\"", backup.display()),
        }]))
    })();
    result.map_err(|error| {
        let recovery = if backup_complete {
            format!("local work is saved; recover with sd recovery import -i \"{}\"", backup.display())
        } else {
            "backup did not finish; local state may be partially saved in refs/stash; inspect the retained recovery metadata before retrying".to_owned()
        };
        RemoteSyncError::Failed(format!(
            "{error}; force-pull backup: {}; {recovery}", backup.display()
        ))
    })
}

fn run_sync(
    context: &WorkspaceContext,
    timestamp: &str,
    options: SyncOptions,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, RemoteSyncError> {
    let home_dir = crate::config::platform_home_dir()
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if let Some(entry) = crate::sidequest_registry::active_sidequest_for_worktree(
        &context.repository,
        &context.worktree,
        &home_dir,
    )
    .map_err(|error| RemoteSyncError::Failed(error.to_string()))?
    {
        if !crate::config::sidequests_enabled_for_repo(Some(Path::new(&entry.repo_root)), &home_dir)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?
        {
            return Err(RemoteSyncError::SidequestsDisabled);
        }
    }
    let pull_options = PullOptions {
        remote: options.remote.clone(),
        preview: options.preview,
        force: options.force,
        fetch_only: false,
        branch: None,
        mode: options.mode,
        sync: true,
    };
    rebase::check_requested_mode(context, timestamp, &pull_options)?;
    let (pulled, prefetched_remote) = pull_core(context, timestamp, &pull_options)?;
    if pulled.status == "conflicted" {
        return Ok(pulled.pull_value(false));
    }
    let push_options = PushOptions {
        remote: options.remote,
        preview: options.preview,
        ..Default::default()
    };
    let (pushed, _) = push_core(
        context,
        timestamp,
        &push_options,
        prefetched_remote.as_ref(),
        hook_journal,
    )
    .map_err(|error| match error {
        // The pull part is already installed, so the user must know that only the push is missing.
        RemoteSyncError::Failed(message)
            if !options.preview && pulled.ours != pulled.previous_tip =>
        {
            RemoteSyncError::Failed(format!(
                "the pull is complete, but the push failed: {message}; run sd sync again"
            ))
        }
        error => error,
    })?;
    let status = if options.preview { "preview" } else { "synced" };
    if options.preview {
        let mut value = json!({
            "status": status,
            "branch": pushed.branch,
            "upstream": format!("{}/{}", pushed.remote, pushed.branch),
            "commit": pushed.ours.to_string(),
            "behind": pulled.behind,
            "ahead": pushed.ahead,
            "pullCommits": commits_value(&pulled.commits),
            "pushCommits": commits_value(&pushed.commits),
            "pullFilesChanged": pulled.files_changed,
            "pushFilesChanged": pushed.files_changed,
        });
        if let Some(remote_tip) = pulled.theirs.or(pushed.theirs) {
            value["remoteTip"] = json!(remote_tip.to_string());
        }
        if let Some(integration) = &pulled.integration {
            integration.add_preview(&mut value);
        }
        return Ok(Value::Array(vec![value]));
    }
    let mut value = json!([{
        "status": status,
        "stream": pushed.stream,
        "remote": pushed.remote,
        "branch": pushed.branch,
        "previousTip": pulled.previous_tip.to_string(),
        "tip": pushed.ours.to_string(),
        "commit": pushed.ours.to_string(),
        "remoteTip": pushed.ours.to_string(),
        "pullStatus": pulled.status,
        "pushStatus": pushed.status,
        "pullAction": pulled.action,
        "pushAction": pushed.action,
        "ahead": pushed.ahead,
        "behind": pulled.behind,
        "pulled": pulled.pulled,
        "pushed": pushed.pushed,
        "pullCommits": commits_value(&pulled.commits),
        "pushCommits": commits_value(&pushed.commits),
        "pullFilesChanged": pulled.files_changed,
        "pushFilesChanged": pushed.files_changed,
    }]);
    if let Some(integration) = &pulled.integration {
        integration.add_result(&mut value[0]);
        value[0]["published"] = json!(true);
    }
    Ok(value)
}

fn pull_core(
    context: &WorkspaceContext,
    timestamp: &str,
    options: &PullOptions,
) -> Result<(Outcome, Option<PrefetchedRemoteTip>), RemoteSyncError> {
    let binding = stream::current_binding(context, timestamp)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if binding.name != DEFAULT_STREAM
        && binding.remote.is_none()
        && options.branch.is_none()
        && !options.fetch_only
    {
        return pull_unbound_named_stream(context, timestamp, &binding, options);
    }

    let target = resolve_target_with_binding(
        context,
        binding.clone(),
        options.remote.as_deref(),
        options.branch.as_deref(),
        options.branch.is_some(),
        true,
    )?;
    if target.stream == DEFAULT_STREAM && options.branch.is_some() {
        return Err(RemoteSyncError::Invalid(
            "'pull <branch>' is only valid for a named stream".to_owned(),
        ));
    }
    let remotes = context.repository.list_remotes().map_err(git_error)?;
    if remotes.is_empty() && target.stream == DEFAULT_STREAM && options.remote.is_none() {
        return Ok((
            Outcome {
                status: "up-to-date".to_owned(),
                stream: target.stream,
                remote: target.remote,
                branch: target.branch,
                target_ref: target.target_ref,
                previous_tip: target.ours,
                ours: target.ours,
                theirs: None,
                ahead: 0,
                behind: 0,
                pulled: 0,
                pushed: 0,
                conflicts: 0,
                commits: Vec::new(),
                files_changed: 0,
                action: Some("no-remote".to_owned()),
                integration: None,
            },
            None,
        ));
    }
    let Some(fetch_remote) = remotes.iter().find(|entry| entry.name == target.remote) else {
        return Err(RemoteSyncError::Failed(format!(
            "no remote '{}' configured",
            target.remote
        )));
    };
    ensure_no_pending_merge(context, options.preview)?;
    if !options.preview && !options.fetch_only && !options.force {
        refuse_dirty_worktree(context)?;
    }
    let remote_tip = fetch_branch(&context.repository, &target.remote, &target.branch)?;
    let prefetched = Some(PrefetchedRemoteTip {
        remote: target.remote.clone(),
        branch: target.branch.clone(),
        tip: remote_tip,
        binding: Some(binding),
        endpoint: fetch_remote.fetch_url.clone(),
        publication: false,
    });
    let Some(theirs) = remote_tip else {
        let remote_name = target.remote.clone();
        let branch_name = target.branch.clone();
        let outcome = Outcome {
            status: "no-remote".to_owned(),
            stream: target.stream,
            remote: remote_name.clone(),
            branch: branch_name.clone(),
            target_ref: target.target_ref,
            previous_tip: target.ours,
            ours: target.ours,
            theirs: None,
            ahead: 0,
            behind: 0,
            pulled: 0,
            pushed: 0,
            conflicts: 0,
            commits: Vec::new(),
            files_changed: 0,
            action: Some("missing".to_owned()),
            integration: None,
        };
        if options.fetch_only || options.preview {
            return Ok((outcome, prefetched));
        }
        return Err(RemoteSyncError::Failed(format!(
            "remote branch {}/{} does not exist",
            remote_name, branch_name
        )));
    };

    crate::progress::phase("Comparing local and remote history");
    let repository = &context.repository;
    let (ahead, behind) = if target.ours == theirs {
        (0, 0)
    } else {
        repository
            .ahead_behind(target.ours, theirs)
            .map_err(git_error)?
    };

    if options.fetch_only {
        let commits = incoming_commits(repository, target.ours, theirs)?;
        let files_changed = incoming_files_changed(repository, target.ours, theirs)?;
        return Ok((
            Outcome {
                status: "fetched".to_owned(),
                stream: target.stream,
                remote: target.remote,
                branch: target.branch,
                target_ref: target.target_ref,
                previous_tip: target.ours,
                ours: target.ours,
                theirs: Some(theirs),
                ahead,
                behind,
                pulled: 0,
                pushed: 0,
                conflicts: 0,
                commits,
                files_changed,
                action: Some("fetch".to_owned()),
                integration: None,
            },
            prefetched,
        ));
    }

    let status = if target.ours == theirs {
        "up-to-date"
    } else if ahead == 0 {
        "fast-forward"
    } else if behind == 0 {
        "ahead"
    } else {
        "diverged"
    };

    if options.preview {
        let commits = if behind > 0 {
            incoming_commits(repository, target.ours, theirs)?
        } else {
            Vec::new()
        };
        let files_changed = incoming_files_changed(repository, target.ours, theirs)?;
        let integration = if status == "diverged" {
            Some(rebase::preview(context, &target, theirs, options)?)
        } else {
            None
        };
        return Ok((
            Outcome {
                status: "preview".to_owned(),
                stream: target.stream,
                remote: target.remote,
                branch: target.branch,
                target_ref: target.target_ref,
                previous_tip: target.ours,
                ours: target.ours,
                theirs: Some(theirs),
                ahead,
                behind,
                pulled: 0,
                pushed: 0,
                conflicts: 0,
                commits,
                files_changed,
                action: Some(status.to_owned()),
                integration,
            },
            prefetched,
        ));
    }

    let outcome = match status {
        "up-to-date" => Outcome {
            status: "up-to-date".to_owned(),
            stream: target.stream,
            remote: target.remote,
            branch: target.branch,
            target_ref: target.target_ref,
            previous_tip: target.ours,
            ours: target.ours,
            theirs: Some(theirs),
            ahead,
            behind,
            pulled: 0,
            pushed: 0,
            conflicts: 0,
            commits: Vec::new(),
            files_changed: 0,
            action: None,
            integration: None,
        },
        "ahead" => Outcome {
            status: "ahead".to_owned(),
            stream: target.stream,
            remote: target.remote,
            branch: target.branch,
            target_ref: target.target_ref,
            previous_tip: target.ours,
            ours: target.ours,
            theirs: Some(theirs),
            ahead,
            behind,
            pulled: 0,
            pushed: 0,
            conflicts: 0,
            commits: Vec::new(),
            files_changed: 0,
            action: None,
            integration: None,
        },
        "fast-forward" => {
            let commits = incoming_commits(repository, target.ours, theirs)?;
            let files_changed = repository
                .diff_commits(target.ours, theirs)
                .map_err(git_error)?
                .len();
            update_target(context, timestamp, &target, theirs)?;
            Outcome {
                status: "fast-forward".to_owned(),
                stream: target.stream,
                remote: target.remote,
                branch: target.branch,
                target_ref: target.target_ref,
                previous_tip: target.ours,
                ours: theirs,
                theirs: Some(theirs),
                ahead,
                behind,
                pulled: behind,
                pushed: 0,
                conflicts: 0,
                commits,
                files_changed,
                action: None,
                integration: None,
            }
        }
        "diverged" => match rebase::integration_mode(context, &target, options.mode)? {
            IntegrationMode::Rebase => rebase::rebase_remote(
                context,
                timestamp,
                &target,
                theirs,
                (ahead, behind),
                options,
            )?,
            IntegrationMode::Merge => merge_remote(
                context,
                timestamp,
                &target,
                theirs,
                (ahead, behind),
                options,
            )?,
        },
        _ => unreachable!(),
    };

    Ok((outcome, prefetched))
}

fn pull_unbound_named_stream(
    context: &WorkspaceContext,
    timestamp: &str,
    binding: &stream::StreamBinding,
    options: &PullOptions,
) -> Result<(Outcome, Option<PrefetchedRemoteTip>), RemoteSyncError> {
    ensure_no_pending_merge(context, options.preview)?;
    let branch = binding.default_branch.as_deref().ok_or_else(|| {
        RemoteSyncError::Failed(format!(
            "stream {} has no recorded local default branch",
            binding.name
        ))
    })?;
    validate_branch(branch)?;
    let default_ref = format!("refs/heads/{branch}");
    let remotes = context.repository.list_remotes().map_err(git_error)?;
    let remote = options.remote.as_deref().or_else(|| {
        remotes
            .iter()
            .find(|entry| entry.name == "origin")
            .map(|entry| entry.name.as_str())
    });
    let remote_tip = remote
        .map(|remote| fetch_branch(&context.repository, remote, branch))
        .transpose()?
        .flatten();
    let prefetched = remotes
        .iter()
        .find(|entry| Some(entry.name.as_str()) == remote)
        .map(|entry| PrefetchedRemoteTip {
            remote: entry.name.clone(),
            branch: branch.to_owned(),
            tip: remote_tip,
            binding: None,
            endpoint: entry.fetch_url.clone(),
            publication: false,
        });
    let remote_name = remote.unwrap_or("local").to_owned();

    crate::progress::phase("Reconciling local changes");
    if options.preview {
        let local_base = context
            .repository
            .resolve_reference(&default_ref)
            .map_err(git_error)?
            .target
            .ok_or_else(|| {
                RemoteSyncError::Failed(format!(
                    "local default branch {branch} has no direct commit target"
                ))
            })?;
        let base = preview_default_tip(context, &default_ref, local_base, remote_tip)?;
        let head = context.repository.head_commit().map_err(git_error)?;
        let action = unbound_reconcile_action(context, base)?;
        let commits = if matches!(action, "fast-forward" | "rebase") {
            incoming_commits(&context.repository, head, base)?
        } else {
            Vec::new()
        };
        let files_changed = incoming_files_changed(&context.repository, head, base)?;
        let outcome = unbound_stream_outcome(
            context,
            binding,
            &remote_name,
            branch,
            UnboundComparison {
                base,
                previous_tip: head,
                head,
                status: "preview",
                action: Some(action),
                pulled: 0,
                conflicts: 0,
                commits,
                files_changed,
            },
        )?;
        return Ok((outcome, prefetched));
    }

    let outcome = context
        .store
        .with_submit_lock(timestamp, |pending, _submit| {
            let current_binding = stream::current_binding(context, timestamp)
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
            if current_binding.name != binding.name
                || current_binding.default_branch.as_deref() != Some(branch)
                || current_binding.remote.is_some()
            {
                return Err(RemoteSyncError::Failed(format!(
                    "stream {} changed while its local pull was starting",
                    binding.name
                )));
            }

            let target = stream::submit_target(context, timestamp)
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
            if target.named_stream.as_deref() != Some(binding.name.as_str()) {
                return Err(RemoteSyncError::Failed(format!(
                    "stream {} is no longer the active named stream",
                    binding.name
                )));
            }
            let old_head = context.repository.head_commit().map_err(git_error)?;
            let current_default = context
                .repository
                .resolve_reference(&default_ref)
                .map_err(git_error)?
                .target
                .ok_or_else(|| {
                    RemoteSyncError::Failed(format!(
                        "local default branch {branch} has no direct commit target"
                    ))
                })?;
            let base = advance_default_tip(context, &default_ref, current_default, remote_tip)?;
            let action = unbound_reconcile_action(context, base)?;
            if action == "up-to-date" || action == "ahead" {
                return unbound_stream_outcome(
                    context,
                    binding,
                    &remote_name,
                    branch,
                    UnboundComparison {
                        base,
                        previous_tip: old_head,
                        head: old_head,
                        status: action,
                        action: None,
                        pulled: 0,
                        conflicts: 0,
                        commits: Vec::new(),
                        files_changed: 0,
                    },
                );
            }

            rebase_unbound_stream(
                context,
                timestamp,
                LocalRebase {
                    binding,
                    branch,
                    remote: &remote_name,
                    stream_ref: &target.reference,
                    old_head,
                    base,
                    action,
                },
                pending,
            )
        })
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))??;
    Ok((outcome, prefetched))
}

fn preview_default_tip(
    context: &WorkspaceContext,
    default_ref: &str,
    local_tip: Oid,
    remote_tip: Option<Oid>,
) -> Result<Oid, RemoteSyncError> {
    let Some(remote_tip) = remote_tip else {
        return Ok(local_tip);
    };
    let (ahead, behind) = context
        .repository
        .ahead_behind(local_tip, remote_tip)
        .map_err(git_error)?;
    if ahead == 0 {
        return Ok(remote_tip);
    }
    if behind == 0 {
        return Ok(local_tip);
    }
    Err(RemoteSyncError::Failed(format!(
        "local default branch {default_ref} has diverged from origin"
    )))
}

fn advance_default_tip(
    context: &WorkspaceContext,
    default_ref: &str,
    local_tip: Oid,
    remote_tip: Option<Oid>,
) -> Result<Oid, RemoteSyncError> {
    let base = preview_default_tip(context, default_ref, local_tip, remote_tip)?;
    if base != local_tip {
        context
            .repository
            .update_reference_cas(default_ref, base, Some(local_tip))
            .map_err(git_error)?;
    }
    Ok(base)
}

fn unbound_reconcile_action(
    context: &WorkspaceContext,
    base: Oid,
) -> Result<&'static str, RemoteSyncError> {
    let head = context.repository.head_commit().map_err(git_error)?;
    if head == base {
        return Ok("up-to-date");
    }
    let (ahead, behind) = context
        .repository
        .ahead_behind(head, base)
        .map_err(git_error)?;
    if ahead == 0 {
        return Ok("fast-forward");
    }
    if behind == 0 {
        return Ok("ahead");
    }
    Ok("rebase")
}

struct UnboundComparison<'a> {
    base: Oid,
    previous_tip: Oid,
    head: Oid,
    status: &'a str,
    action: Option<&'a str>,
    pulled: usize,
    conflicts: usize,
    commits: Vec<PulledCommit>,
    files_changed: usize,
}

fn unbound_stream_outcome(
    context: &WorkspaceContext,
    binding: &stream::StreamBinding,
    remote: &str,
    branch: &str,
    comparison: UnboundComparison<'_>,
) -> Result<Outcome, RemoteSyncError> {
    let (ahead, behind) = context
        .repository
        .ahead_behind(comparison.head, comparison.base)
        .map_err(git_error)?;
    Ok(Outcome {
        status: comparison.status.to_owned(),
        stream: binding.name.clone(),
        remote: remote.to_owned(),
        branch: branch.to_owned(),
        target_ref: format!("refs/sd/streams/{}", binding.name),
        previous_tip: comparison.previous_tip,
        ours: comparison.head,
        theirs: Some(comparison.base),
        ahead,
        behind,
        pulled: comparison.pulled,
        pushed: 0,
        conflicts: comparison.conflicts,
        commits: comparison.commits,
        files_changed: comparison.files_changed,
        action: comparison.action.map(str::to_owned),
        integration: None,
    })
}

mod rebase;
use rebase::Integration;
mod transport;
pub(crate) use transport::fetch_branch;
use transport::*;
pub(crate) use transport::{
    commit_count_from_root, resolve_remote_tip_with_context, ResolvedRemoteTip, TipSource,
};
pub(crate) use transport::{
    parse_expected_endpoint, parse_expected_source, recheck_submit_endpoint, run_push_with_context,
    validate_push_preconditions, PrefetchedRemoteTip,
};

#[cfg(test)]
mod tests;
