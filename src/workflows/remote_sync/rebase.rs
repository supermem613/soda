//! Pull that replays unpublished local commits on the remote tip.
//!
//! INVARIANT: The new commits are complete before the branch, the index, or the worktree changes.
//! A refusal therefore leaves the repository as it was.

use super::*;
use crate::config::{ConfigKey, ConfigResolver};
use crate::merge::rebase::check_source;

/// Holds the local tip from before the last rebase pull. One reference for each stream is enough,
/// because the reflog of the branch keeps the older tips.
const RECOVERY_REF: &str = "refs/sd/recovery/pull-rebase/default";

#[derive(Debug)]
struct ReplayedCommit {
    old: Oid,
    subject: String,
    new: Option<Oid>,
}

#[derive(Debug)]
struct Refusal {
    code: &'static str,
    message: String,
    commit: Option<Oid>,
    /// The position of the commit in the replay. The first commit is 1.
    step: Option<usize>,
    paths: Vec<String>,
}

impl Refusal {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            commit: None,
            step: None,
            paths: Vec::new(),
        }
    }

    fn at(mut self, step: usize, commit: Oid) -> Self {
        self.step = Some(step);
        self.commit = Some(commit);
        self
    }

    fn with_paths(mut self, paths: Vec<String>) -> Self {
        self.paths = paths;
        self
    }

    /// Names the merge only if a merge can succeed where the rebase cannot.
    fn hint(&self, sync: bool) -> &'static str {
        let merge_can_fail = matches!(
            self.code,
            "operation-in-progress"
                | "unrelated-histories"
                | "no-commits"
                | "commit-policy"
                | "open-files"
                | "ignored-files"
        );
        match (sync, merge_can_fail) {
            (false, true) => "Nothing was changed. Correct the reason and pull again.",
            (false, false) => "Nothing was changed. Correct the reason and pull again, or use `sd pull -M merge` to join both histories with a merge commit.",
            (true, true) => "Nothing was changed or published. Correct the reason and sync again.",
            (true, false) => "Nothing was changed or published. Correct the reason and sync again, or use `sd sync -M merge` to join both histories with a merge commit.",
        }
    }

    fn value(&self) -> Value {
        let mut value = json!({ "code": self.code });
        if let Some(commit) = self.commit {
            value["commit"] = json!(commit.to_string());
        }
        if let Some(step) = self.step {
            value["step"] = json!(step);
        }
        if !self.paths.is_empty() {
            value["paths"] = json!(self.paths);
        }
        value
    }
}

enum Stop {
    Refused(Refusal),
    Failed(RemoteSyncError),
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<GitRepositoryError> for Stop {
    fn from(error: GitRepositoryError) -> Self {
        Self::Failed(git_error(error))
    }
}

/// How a pull joins two histories that both have new commits.
#[derive(Debug)]
pub(super) struct Integration {
    mode: IntegrationMode,
    base: Option<Oid>,
    /// The local commits, oldest first. A merge replays none.
    replay: Vec<ReplayedCommit>,
    tip: Option<Oid>,
    refusal: Option<Refusal>,
    /// True if `sd sync` asked for this pull.
    sync: bool,
}

impl Integration {
    fn new(mode: IntegrationMode, sync: bool) -> Self {
        Self {
            mode,
            base: None,
            replay: Vec::new(),
            tip: None,
            refusal: None,
            sync,
        }
    }

    /// Builds the new commits without a change to the branch, the index, or the worktree.
    fn plan(
        context: &WorkspaceContext,
        target: &StreamTarget,
        theirs: Oid,
        sync: bool,
    ) -> Result<Self, RemoteSyncError> {
        let _sample = crate::perf::sample("sync:plan-rebase");
        let mut integration = Self::new(IntegrationMode::Rebase, sync);
        match integration.build(context, target, theirs) {
            Ok(()) => {}
            Err(Stop::Refused(refusal)) => integration.refusal = Some(refusal),
            Err(Stop::Failed(error)) => return Err(error),
        }
        crate::perf::event("sync:replayed-commits", integration.replay.len());
        Ok(integration)
    }

    fn build(
        &mut self,
        context: &WorkspaceContext,
        target: &StreamTarget,
        theirs: Oid,
    ) -> Result<(), Stop> {
        let repository = &context.repository;
        refuse_open_transaction(context)?;
        let base = repository
            .merge_base(target.ours, theirs)
            .map_err(|error| match &error {
                GitRepositoryError::Reference(details) if details.code == "NotFound" => {
                    Stop::Refused(Refusal::new(
                        "unrelated-histories",
                        "the local and remote histories have no common commit",
                    ))
                }
                _ => Stop::Failed(git_error(error)),
            })?;
        self.base = Some(base);
        self.replay = repository
            .list_commits_between(theirs, target.ours)?
            .into_iter()
            .rev()
            .map(|commit| ReplayedCommit {
                old: commit.oid,
                subject: commit.summary,
                new: None,
            })
            .collect();
        for (index, commit) in self.replay.iter().enumerate() {
            let refused = |code, message| {
                Stop::Refused(Refusal::new(code, message).at(index + 1, commit.old))
            };
            // A signed commit fails here, because a new commit cannot keep the signature.
            check_source(repository, commit.old)
                .map_err(|error| refused("unsupported-commit", error.to_string()))?
                .map_err(|(code, message)| refused(code, message))?;
        }
        let Some(oldest) = self.replay.first().map(|commit| commit.old) else {
            return Err(Refusal::new("no-commits", "there are no local commits to rebase").into());
        };
        // The commits are one line now, so anything that has a later commit has the oldest one too.
        refuse_published(context, oldest)?;
        refuse_dependent_streams(repository, oldest)?;
        repository
            .require_commit_allowed()
            .map_err(|error| Refusal::new("commit-policy", error.to_string()))?;

        let mut tip = theirs;
        for (index, commit) in self.replay.iter_mut().enumerate() {
            tip = replay(repository, tip, commit.old, index + 1)?;
            commit.new = Some(tip);
        }
        let blocking = repository.changes_blocking_update(Some(tip))?;
        if !blocking.is_empty() {
            let message = format!(
                "opened or modified files block the rebase: {}",
                blocking.join(", ")
            );
            return Err(Refusal::new("open-files", message)
                .with_paths(blocking)
                .into());
        }
        repository
            .check_ignored_checkout_collisions(tip)
            .map_err(|error| Refusal::new("ignored-files", error.to_string()))?;
        self.tip = Some(tip);
        Ok(())
    }

    pub(super) fn add_preview(&self, value: &mut Value) {
        value["mode"] = json!(self.mode);
        value["action"] = json!(self.mode);
        value["rewritesHistory"] = json!(self.mode == IntegrationMode::Rebase);
        if self.mode == IntegrationMode::Merge {
            return;
        }
        value["mergeBase"] = json!(self.base.map(|base| base.to_string()));
        value["replay"] = self
            .replay
            .iter()
            .map(|commit| json!({ "sha": commit.old.to_string(), "subject": commit.subject }))
            .collect();
        if let Some(refusal) = &self.refusal {
            value["blocked"] = refusal.value();
            value["blocked"]["error"] = json!(refusal.message);
            value["blocked"]["hint"] = json!(refusal.hint(self.sync));
        }
    }

    pub(super) fn add_result(&self, value: &mut Value) {
        value["mode"] = json!(self.mode);
        value["mergeBase"] = json!(self.base.map(|base| base.to_string()));
        value["replayed"] = json!(self.replay.len());
        value["rewrittenCommits"] = self
            .replay
            .iter()
            .map(|commit| {
                json!({
                    "old": commit.old.to_string(),
                    "new": commit.new.map(|new| new.to_string()),
                    "subject": commit.subject,
                })
            })
            .collect();
        value["recoveryRef"] = json!(RECOVERY_REF);
        value["published"] = json!(false);
    }
}

/// Refuses `-M` where it could have no effect.
pub(super) fn check_requested_mode(
    context: &WorkspaceContext,
    timestamp: &str,
    options: &PullOptions,
) -> Result<(), RemoteSyncError> {
    let Some(mode) = options.mode else {
        return Ok(());
    };
    // `sd sync -f` keeps the local commits, so the mode still has an effect there.
    if (options.force && !options.sync) || options.fetch_only {
        return Err(RemoteSyncError::Invalid(
            "-M cannot be used with -f or -e".to_owned(),
        ));
    }
    let binding = stream::current_binding(context, timestamp)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if binding.name == DEFAULT_STREAM {
        return Ok(());
    }
    if binding.remote.is_none() && options.branch.is_none() {
        return Err(RemoteSyncError::Invalid(format!(
            "stream {} has no remote binding and always rebases on the default branch; omit -M",
            binding.name
        )));
    }
    if mode == IntegrationMode::Rebase {
        return Err(RemoteSyncError::Invalid(format!(
            "-M rebase works only on the default stream; stream {} pulls with a merge",
            binding.name
        )));
    }
    Ok(())
}

pub(super) fn integration_mode(
    context: &WorkspaceContext,
    target: &StreamTarget,
    requested: Option<IntegrationMode>,
) -> Result<IntegrationMode, RemoteSyncError> {
    if let Some(mode) = requested {
        return Ok(mode);
    }
    // A named stream publishes its commits for review, so a pull must not rewrite them.
    if target.stream != DEFAULT_STREAM {
        return Ok(IntegrationMode::Merge);
    }
    let failed = |error: crate::config::ConfigError| RemoteSyncError::Failed(error.to_string());
    let key = ConfigKey::PullIntegrationMode;
    let value = ConfigResolver::new(
        crate::config::platform_home_dir().map_err(failed)?,
        Some(context.repo_root.clone()),
        std::collections::BTreeMap::new(),
    )
    .resolve(key)
    .map_err(failed)?
    .ok_or_else(|| RemoteSyncError::Failed(format!("missing {key}")))?
    .value;
    IntegrationMode::parse(&value)
        .map_err(|message| RemoteSyncError::Failed(format!("{key} {message}")))
}

pub(super) fn preview(
    context: &WorkspaceContext,
    target: &StreamTarget,
    theirs: Oid,
    options: &PullOptions,
) -> Result<Integration, RemoteSyncError> {
    match integration_mode(context, target, options.mode)? {
        IntegrationMode::Rebase => Integration::plan(context, target, theirs, options.sync),
        mode => Ok(Integration::new(mode, options.sync)),
    }
}

pub(super) fn rebase_remote(
    context: &WorkspaceContext,
    timestamp: &str,
    target: &StreamTarget,
    theirs: Oid,
    (ahead, behind): (usize, usize),
    options: &PullOptions,
) -> Result<Outcome, RemoteSyncError> {
    crate::progress::phase("Replaying local commits");
    let integration = Integration::plan(context, target, theirs, options.sync)?;
    if let Some(refusal) = &integration.refusal {
        return Err(RemoteSyncError::Rebase(
            refusal.message.clone(),
            refusal.value(),
            refusal.hint(options.sync),
        ));
    }
    let tip = integration
        .tip
        .ok_or_else(|| RemoteSyncError::Failed("the rebase has no result".to_owned()))?;
    crate::locks::run_guarded(
        context.store.lock_path(),
        crate::locks::LockOptions::default(),
        || install(context, timestamp, target, tip).map_err(|error| error.to_string()),
    )
    .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    let repository = &context.repository;
    Ok(Outcome {
        status: "rebased".to_owned(),
        stream: target.stream.clone(),
        remote: target.remote.clone(),
        branch: target.branch.clone(),
        target_ref: target.target_ref.clone(),
        previous_tip: target.ours,
        ours: tip,
        theirs: Some(theirs),
        ahead,
        behind,
        pulled: behind,
        pushed: 0,
        conflicts: 0,
        commits: incoming_commits(repository, target.ours, theirs)?,
        files_changed: repository.diff_commits(target.ours, tip)?.len(),
        action: Some("rebase".to_owned()),
        integration: Some(integration),
    })
}

/// Moves the branch, the index, and the worktree to the finished commits.
fn install(
    context: &WorkspaceContext,
    timestamp: &str,
    target: &StreamTarget,
    tip: Oid,
) -> Result<(), RemoteSyncError> {
    ensure_no_pending_merge(context, false)?;
    let current = resolve_target(context, timestamp, None, None, false, true)?;
    if (&current.stream, &current.target_ref) != (&target.stream, &target.target_ref) {
        return Err(RemoteSyncError::Failed(
            "the current stream changed during the pull; pull again".to_owned(),
        ));
    }
    context
        .repository
        .update_reference(RECOVERY_REF, target.ours)?;
    // The checkout compares the branch with the old tip and restores it if a step fails.
    update_target(context, timestamp, target, tip)
}

/// Applies the change of one commit to `tip` and returns the new commit.
fn replay(repository: &GitRepository, tip: Oid, id: Oid, step: usize) -> Result<Oid, Stop> {
    let _sample = crate::perf::sample("sync:replay-commit");
    let source = repository.replay_source(id)?;
    let [parent] = source.parent_oids.as_slice() else {
        return Err(
            Refusal::new("merge-commit", format!("cannot rebase merge commit {id}"))
                .at(step, id)
                .into(),
        );
    };
    let merged = repository.merge_commits(*parent, tip, id)?;
    if !merged.conflicts.is_empty() {
        let paths = merged
            .conflicts
            .into_iter()
            .map(|conflict| conflict.path)
            .collect::<Vec<_>>();
        let message = format!(
            "commit {id} at step {step} conflicts with the remote changes: {}",
            paths.join(", ")
        );
        return Err(Refusal::new("conflict", message)
            .at(step, id)
            .with_paths(paths)
            .into());
    }
    if merged.partial_tree == repository.commit_tree_id(tip)? {
        let message =
            format!("commit {id} at step {step} has no change left, because the remote has it");
        return Err(Refusal::new("already-applied", message).at(step, id).into());
    }
    Ok(repository.commit_object(
        merged.partial_tree,
        &[tip],
        &source.message,
        &source.author,
        &source.committer,
    )?)
}

fn refuse_open_transaction(context: &WorkspaceContext) -> Result<(), Stop> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let (stored, _) = conflicts::read_conflict_store(&paths.conflicts_path(&context.worktree))
        .map_err(|error| Stop::Failed(RemoteSyncError::Failed(error.to_string())))?;
    if context.repository.info().state != crate::git_engine::RepositoryState::Clean
        || paths.merge_transaction_path(&context.worktree).is_file()
        || !stored.conflicts.is_empty()
    {
        return Err(Refusal::new(
            "operation-in-progress",
            "another merge, rebase, or conflict is not finished",
        )
        .into());
    }
    Ok(())
}

/// A commit can be public even if the bound branch does not have it.
fn refuse_published(context: &WorkspaceContext, oldest: Oid) -> Result<(), Stop> {
    let repository = &context.repository;
    let refused = |place: &str| {
        Refusal::new(
            "published-commit",
            format!("commit {oldest} is already published in {place}; a rebase would rewrite it"),
        )
        .at(1, oldest)
    };
    if let Some(branch) = repository.remote_branches_containing(oldest)?.first() {
        return Err(refused(branch).into());
    }
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let state = stream::read_streams_state_file(&paths.streams_path())
        .map_err(|error| Stop::Failed(RemoteSyncError::Failed(error)))?;
    for entry in state.iter().flat_map(|state| state.streams.values()) {
        let Some(pushed) = entry.extra.get("lastPushedTip").and_then(Value::as_str) else {
            continue;
        };
        // The old tip can be absent after a cleanup of the repository. The remote branches above
        // are the evidence for it then.
        let Ok(pushed) = repository.resolve_commitish(pushed) else {
            continue;
        };
        if repository.is_ancestor(oldest, pushed)? {
            return Err(refused(&format!("the last push of stream {}", entry.name)).into());
        }
    }
    Ok(())
}

/// WHY: A sidequest records the commit that it started from. After a rewrite of that commit, it
/// could not refresh or finish, and its merge would bring the old commits back.
fn refuse_dependent_streams(repository: &GitRepository, oldest: Oid) -> Result<(), Stop> {
    const STREAMS: &str = "refs/sd/streams/";
    for reference in repository.list_references(STREAMS)? {
        let Some(tip) = reference.target else {
            continue;
        };
        if repository.is_ancestor(oldest, tip)? {
            let name = reference.name.strip_prefix(STREAMS).unwrap_or_default();
            let message = format!(
                "stream {name} started from local commit {oldest}; finish or delete the stream first"
            );
            return Err(Refusal::new("dependent-stream", message)
                .at(1, oldest)
                .into());
        }
    }
    Ok(())
}
