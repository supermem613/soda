use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{ObjectType, Oid};
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::workspace::DEFAULT_CHANGELIST;

#[derive(Debug)]
pub enum FilesError {
    Invalid(String),
    Failed(String),
    Publication(crate::remote_sync::RemoteSyncError),
}

impl fmt::Display for FilesError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
            Self::Publication(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for FilesError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, FilesError> {
    let mut separator = false;
    let mut status_mode = false;
    for argument in args {
        if argument == "--" {
            separator = true;
        } else if !separator && argument == "-s" {
            status_mode = true;
            break;
        }
    }

    if !status_mode {
        let mut separator = false;
        for argument in args {
            if argument == "--" {
                separator = true;
                continue;
            }
            if separator {
                continue;
            }
            if matches!(
                argument.as_str(),
                "-T" | "-0" | "-r" | "-u" | "-p" | "-b" | "-B" | "-H"
            ) {
                return Err(FilesError::Invalid(format!("{argument} requires -s")));
            }
        }
        return run_legacy(args, requested_root);
    }

    run_status(args, requested_root)
}

fn run_legacy(args: &[String], requested_root: &Path) -> Result<Value, FilesError> {
    if args.is_empty() {
        return Err(FilesError::Invalid("usage: files <pattern>...".to_owned()));
    }

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| FilesError::Failed(error.to_string()))?;
    let mut revision = None;
    let mut selectors = Vec::new();
    for argument in args {
        let (path, requested_revision) = split_path_revision(argument);
        if let Some(requested_revision) = requested_revision {
            if revision.is_some_and(|previous| previous != requested_revision) {
                return Err(FilesError::Invalid(
                    "one revision per files query.".to_owned(),
                ));
            }
            revision = Some(requested_revision);
        }
        selectors.push(if path.is_empty() { "**" } else { path });
    }
    let commit = resolve_revision(&repository, revision)?;
    let mut patterns = Vec::new();
    for selector in selectors {
        patterns.extend(tracked_path_patterns_at(
            selector,
            requested_root,
            &repository,
            commit,
        )?);
    }
    let records = matched_tracked_blobs_at(&repository, commit, &patterns)?
        .into_iter()
        .map(|(path, _)| json!({ "path": path }))
        .collect();

    Ok(Value::Array(records))
}

#[derive(Default)]
struct FilesStatusArgs {
    status: bool,
    path_source: Option<String>,
    nul_delimited: bool,
    revision: Option<String>,
    live_upstream: bool,
    live_push: bool,
    bound_only: bool,
    history: bool,
    binding: Option<String>,
    paths: Vec<String>,
}

fn run_status(args: &[String], requested_root: &Path) -> Result<Value, FilesError> {
    let mut parsed = FilesStatusArgs::default();
    let mut index = 0;
    let mut positional_only = false;

    while index < args.len() {
        let argument = args[index].as_str();
        if positional_only {
            parsed.paths.push(argument.to_owned());
        } else {
            match argument {
                "--" => positional_only = true,
                "-s" => parsed.status = true,
                "-T" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| FilesError::Invalid("-f requires <file|->".to_owned()))?;
                    if parsed.path_source.replace(value.to_owned()).is_some() {
                        return Err(FilesError::Invalid(
                            "files -s accepts at most one -T".to_owned(),
                        ));
                    }
                }
                "-0" => parsed.nul_delimited = true,
                "-r" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| FilesError::Invalid("-r requires <rev|none>".to_owned()))?;
                    if parsed.revision.replace(value.to_owned()).is_some() {
                        return Err(FilesError::Invalid(
                            "files -s accepts at most one -r".to_owned(),
                        ));
                    }
                }
                "-u" => parsed.live_upstream = true,
                "-p" => parsed.live_push = true,
                "-B" => parsed.bound_only = true,
                "-H" => parsed.history = true,
                "-b" => {
                    index += 1;
                    let value = args.get(index).ok_or_else(|| {
                        FilesError::Invalid("-b requires <branch> or <remote>/<branch>".to_owned())
                    })?;
                    if parsed.binding.replace(value.to_owned()).is_some() {
                        return Err(FilesError::Invalid(
                            "files -s accepts at most one -b".to_owned(),
                        ));
                    }
                }
                value if value.starts_with('-') => {
                    return Err(FilesError::Invalid(
                        "usage: files -s [-T <file|->] [-0] [-r <rev|none>] [-u|-p] [-b <branch>] [--] [pattern...]"
                            .to_owned(),
                    ));
                }
                value => parsed.paths.push(value.to_owned()),
            }
        }
        index += 1;
    }

    if parsed.history && !parsed.bound_only {
        return Err(FilesError::Invalid("-H requires -B".to_owned()));
    }
    if parsed.bound_only && !parsed.live_push {
        return Err(FilesError::Invalid("-B requires -p".to_owned()));
    }
    if parsed.nul_delimited && parsed.path_source.is_none() {
        return Err(FilesError::Invalid("-0 requires -T <file|->".to_owned()));
    }
    if (parsed.live_upstream || parsed.live_push) && parsed.revision.is_some() {
        return Err(FilesError::Invalid(
            "-u and -p cannot be used with -r".to_owned(),
        ));
    }
    if parsed.live_upstream && parsed.live_push {
        return Err(FilesError::Invalid(
            "-u and -p cannot be used together".to_owned(),
        ));
    }
    if parsed.paths.is_empty() && parsed.path_source.is_none() {
        return Err(FilesError::Invalid(
            "files -s requires at least one path/pattern or -T".to_owned(),
        ));
    }

    let timestamp = current_timestamp()?;
    let context = if parsed.bound_only {
        crate::workspace_init::readonly_workspace(requested_root)
    } else {
        let repository = GitRepository::discover(requested_root)
            .map_err(|error| FilesError::Failed(error.to_string()))?;
        crate::workspace_init::cli_workspace_from_repository(repository, timestamp.clone())
    }
    .map_err(|error| FilesError::Failed(error.to_string()))?;
    let repository = &context.repository;
    let repo_root = context.repo_root.as_path();
    let head = if parsed.bound_only {
        repository.optional_head_commit()
    } else {
        repository.head_commit().map(Some)
    }
    .map_err(|error| FilesError::Failed(error.to_string()))?;

    let mut targets: BTreeSet<String> = BTreeSet::new();
    let mut has_selector = false;

    if let Some(source) = parsed.path_source.as_deref() {
        let raw_paths =
            crate::cli::path_list::read_path_list(source, parsed.nul_delimited, requested_root)
                .map_err(|error| match error {
                    crate::cli::path_list::PathListError::Invalid(message) => {
                        FilesError::Invalid(message)
                    }
                    crate::cli::path_list::PathListError::Failed(message) => {
                        FilesError::Failed(message)
                    }
                })?;
        let literal_paths = crate::cli::path_list::resolve_literal_repo_paths(
            &raw_paths,
            repo_root,
            requested_root,
        )
        .map_err(|error| match error {
            crate::cli::path_list::PathListError::Invalid(message) => FilesError::Invalid(message),
            crate::cli::path_list::PathListError::Failed(message) => FilesError::Failed(message),
        })?;
        targets.extend(literal_paths);
    }

    for raw_path in &parsed.paths {
        if is_status_selector(raw_path, repo_root, requested_root) {
            has_selector = true;
            if let Some(head) = head {
                targets.extend(expand_tracked_paths_at(
                    raw_path,
                    head,
                    repository,
                    requested_root,
                )?);
            }
        } else {
            let literal_paths = crate::cli::path_list::resolve_literal_repo_paths(
                std::slice::from_ref(raw_path),
                repo_root,
                requested_root,
            )
            .map_err(|error| match error {
                crate::cli::path_list::PathListError::Invalid(message) => {
                    FilesError::Invalid(message)
                }
                crate::cli::path_list::PathListError::Failed(message) => {
                    FilesError::Failed(message)
                }
            })?;
            targets.extend(literal_paths);
        }
    }

    let pending_path = context.store.pending_path();
    let (mut pending, _) = crate::sidecar::read_pending(
        &pending_path,
        crate::workspace::default_pending_state(timestamp.clone()),
    )
    .map_err(|error| FilesError::Failed(error.to_string()))?;
    if parsed.bound_only {
        crate::reconcile::reconcile_pending(repository, &mut pending, &timestamp)
            .map_err(|error| FilesError::Failed(error.to_string()))?;
    }

    let mut opened_by_path: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (name, value) in &pending.changelists {
        for opened_file in &value.files {
            for path in std::iter::once(opened_file.workspace_path.as_str())
                .chain(opened_file.moved_from.as_deref())
            {
                if let Some(key) = pending_opened_repo_relative(repo_root, path) {
                    let owners = opened_by_path.entry(key).or_default();
                    if owners.last().copied() != Some(name.as_str()) {
                        owners.push(name);
                    }
                }
            }
        }
    }

    let native = repository.native_repository();
    let head_tree = head
        .map(|oid| native.find_commit(oid).and_then(|commit| commit.tree()))
        .transpose()
        .map_err(|error| FilesError::Failed(format!("could not read HEAD tree: {error}")))?;

    let mut decided_clean: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut ignored_cache: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();

    if has_selector {
        for entry in repository
            .raw_worktree_status()
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if !entry.ignored
                && (entry.conflicted || !entry.staged.is_empty() || !entry.worktree.is_empty())
            {
                let key = crate::workspace::normalize_workspace_path(&entry.path);
                opened_by_path
                    .entry(key)
                    .or_insert_with(|| vec![DEFAULT_CHANGELIST]);
            }
        }

        for raw_path in &parsed.paths {
            if is_status_selector(raw_path, repo_root, requested_root) {
                let selector = crate::path_policy::resolve_opened_filter_selector(
                    raw_path,
                    repo_root,
                    requested_root,
                    |relative| {
                        head.is_some_and(|oid| {
                            repository
                                .tree_has_directory(oid, relative)
                                .unwrap_or(false)
                        })
                    },
                )
                .map_err(|error| match error {
                    crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                        FilesError::Invalid(message)
                    }
                    crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                        FilesError::Failed(message)
                    }
                })?;
                for candidate in opened_by_path.keys() {
                    let matches = match &selector {
                        crate::path_policy::OpenedSelector::Literal(literal) => {
                            candidate.as_str()
                                == crate::workspace::normalize_workspace_path(literal).as_str()
                        }
                        crate::path_policy::OpenedSelector::Pattern(pattern) => {
                            glob_match(pattern, candidate)
                        }
                    };
                    if matches {
                        targets.insert(candidate.clone());
                    }
                }
            }
        }
    } else {
        // WHY: Literal-only queries know the exact target set up front; probe only targets not
        // already recorded in pending.json instead of scanning the entire worktree.
        let mut unchecked_tracked: Vec<&str> = Vec::new();
        let mut unchecked_untracked: Vec<&str> = Vec::new();
        for path in &targets {
            let normalized = crate::workspace::normalize_workspace_path(path);
            if opened_by_path.contains_key(&normalized) {
                continue;
            }
            if head_tree
                .as_ref()
                .is_some_and(|tree| tree.get_path(Path::new(path)).is_ok())
            {
                unchecked_tracked.push(path.as_str());
            } else {
                unchecked_untracked.push(path.as_str());
            }
        }
        let mut probed_tracked = vec![false; unchecked_tracked.len()];
        if let Some(head) = head.filter(|_| !unchecked_tracked.is_empty()) {
            repository
                .probe_tracked_regular_worktree_statuses(
                    head,
                    &unchecked_tracked,
                    |position, outcome| {
                        probed_tracked[position] = true;
                        let path = unchecked_tracked[position];
                        let normalized = crate::workspace::normalize_workspace_path(path);
                        if outcome.is_some() {
                            opened_by_path
                                .entry(normalized)
                                .or_insert_with(|| vec![DEFAULT_CHANGELIST]);
                        } else {
                            decided_clean.insert(normalized);
                        }
                    },
                )
                .map_err(|error| FilesError::Failed(error.to_string()))?;
        }
        let index = native
            .index()
            .map_err(|error| FilesError::Failed(format!("could not read Git index: {error}")))?;
        let active_status = git2::Status::CONFLICTED
            | git2::Status::INDEX_NEW
            | git2::Status::INDEX_MODIFIED
            | git2::Status::INDEX_DELETED
            | git2::Status::INDEX_RENAMED
            | git2::Status::INDEX_TYPECHANGE
            | git2::Status::WT_NEW
            | git2::Status::WT_MODIFIED
            | git2::Status::WT_DELETED
            | git2::Status::WT_RENAMED
            | git2::Status::WT_TYPECHANGE;
        for (position, &path) in unchecked_tracked.iter().enumerate() {
            if probed_tracked[position] {
                continue;
            }
            if let Ok(status) = native.status_file(Path::new(path)) {
                if !status.contains(git2::Status::IGNORED) && status.intersects(active_status) {
                    let normalized = crate::workspace::normalize_workspace_path(path);
                    opened_by_path
                        .entry(normalized)
                        .or_insert_with(|| vec![DEFAULT_CHANGELIST]);
                }
            }
        }
        for path in unchecked_untracked {
            let ignored = repository
                .is_path_ignored(path)
                .map_err(|error| FilesError::Failed(error.to_string()))?;
            ignored_cache.insert(path.to_owned(), ignored);
            if ignored {
                continue;
            }
            let path_ref = Path::new(path);
            let in_index = index.get_path(path_ref, 0).is_some();
            if !in_index && std::fs::symlink_metadata(repo_root.join(path_ref)).is_err() {
                continue;
            }
            if let Ok(status) = native.status_file(path_ref) {
                if !status.contains(git2::Status::IGNORED) && status.intersects(active_status) {
                    let normalized = crate::workspace::normalize_workspace_path(path);
                    opened_by_path
                        .entry(normalized)
                        .or_insert_with(|| vec![DEFAULT_CHANGELIST]);
                }
            }
        }
    }

    let push_status = if parsed.live_push {
        Some(resolve_live_push_status(
            &context, &timestamp, head, &parsed,
        )?)
    } else {
        None
    };
    let remote_comparison = match push_status.as_ref() {
        Some(status) => Some(status.resolved.tip),
        None => resolve_status_remote_comparison(
            &context,
            &timestamp,
            parsed.revision.as_deref(),
            parsed.live_upstream,
            parsed.binding.as_deref(),
        )?,
    };
    let remote_tree = remote_comparison
        .as_ref()
        .and_then(|comparison| *comparison)
        .map(|remote_oid| {
            native
                .find_commit(remote_oid)
                .and_then(|commit| commit.tree())
                .map_err(|error| FilesError::Failed(format!("could not read remote tree: {error}")))
        })
        .transpose()?;

    let mut records = Vec::with_capacity(targets.len());
    for path in &targets {
        let path_ref = Path::new(path);
        let head_blob_oid = head_tree
            .as_ref()
            .and_then(|tree| tree.get_path(path_ref).ok())
            .filter(|entry| entry.kind() == Some(git2::ObjectType::Blob))
            .map(|entry| entry.id());
        let tracked = head_blob_oid.is_some();
        let ignored = if tracked {
            false
        } else if let Some(&cached) = ignored_cache.get(path) {
            cached
        } else {
            repository
                .is_path_ignored(path)
                .map_err(|error| FilesError::Failed(error.to_string()))?
        };

        let normalized = crate::workspace::normalize_workspace_path(path);
        let owners = opened_by_path
            .get(&normalized)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let changelist = owners
            .iter()
            .copied()
            .find(|name| *name != DEFAULT_CHANGELIST)
            .or_else(|| owners.first().copied());
        let opened = changelist.is_some();

        let remote_blob_oid = match remote_tree.as_ref().map(|tree| tree.get_path(path_ref)) {
            Some(Ok(entry)) if entry.kind() == Some(git2::ObjectType::Blob) => Some(entry.id()),
            Some(Err(error)) if error.code() != git2::ErrorCode::NotFound => {
                return Err(FilesError::Failed(format!(
                    "could not inspect remote path {path}: {error}"
                )));
            }
            _ => None,
        };
        let remote_exists = remote_comparison.map(|_| remote_blob_oid.is_some());
        let matches_remote_tip = match remote_blob_oid {
            None => remote_exists,
            Some(remote_oid) => {
                if head_blob_oid == Some(remote_oid) && decided_clean.contains(&normalized) {
                    Some(true)
                } else {
                    match std::fs::read(repo_root.join(path_ref)).ok() {
                        None => Some(false),
                        Some(worktree_bytes) => {
                            let exact_oid_match =
                                git2::Oid::hash_object(git2::ObjectType::Blob, &worktree_bytes)
                                    .is_ok_and(|oid| oid == remote_oid);
                            if exact_oid_match {
                                Some(true)
                            } else {
                                let remote_blob =
                                    native.find_blob(remote_oid).map_err(|error| {
                                        FilesError::Failed(format!(
                                            "could not read remote blob: {error}"
                                        ))
                                    })?;
                                Some(bytes_equal_ignoring_crlf(
                                    &worktree_bytes,
                                    remote_blob.content(),
                                ))
                            }
                        }
                    }
                }
            }
        };

        let mut record = json!({
            "path": path,
            "tracked": tracked,
            "ignored": ignored,
            "opened": opened,
            "changelist": changelist,
            "remoteExists": remote_exists,
            "matchesRemoteTip": matches_remote_tip,
        });
        if parsed.live_push {
            record["owners"] = json!(owners);
        }
        records.push(record);
    }

    match push_status {
        Some(status) => {
            let mut result = json!({
                "files": records,
                "head": head.map(|oid| oid.to_string()),
                "remote": status.resolved.remote,
                "remoteBranch": status.resolved.branch,
                "remoteTip": status.resolved.tip.map(|oid| oid.to_string()),
                "ahead": status.ahead,
                "behind": status.behind,
                "pushEndpoint": status.resolved.push_endpoint,
                "pushEndpointId": status.resolved.push_endpoint_id,
            });
            if parsed.bound_only {
                result["headState"] = json!(if head.is_some() { "present" } else { "unborn" });
                result["destinationExists"] = json!(status.resolved.tip.is_some());
            }
            if parsed.history {
                let commits = crate::history::outgoing_commits(
                    repository,
                    &status.resolved,
                    status.resolved.tip,
                    None,
                    Some(&|path| targets.contains(path)),
                )
                .map_err(|error| FilesError::Failed(error.to_string()))?;
                result["commits"] = Value::Array(commits);
                result["fullHistory"] = Value::Bool(true);
            }
            Ok(result)
        }
        None => Ok(Value::Array(records)),
    }
}

fn is_status_selector(raw_path: &str, repo_root: &Path, requested_root: &Path) -> bool {
    raw_path.contains("...")
        || raw_path.contains('*')
        || raw_path.contains('?')
        || raw_path == "."
        || raw_path.replace('\\', "/").ends_with('/')
        || repo_root.join(raw_path).is_dir()
        || requested_root.join(raw_path).is_dir()
}

fn pending_opened_repo_relative(repo_root: &Path, workspace_path: &str) -> Option<String> {
    let path = Path::new(workspace_path);
    let relative = if path.is_absolute() {
        crate::git_engine::rel_repo_path(path, repo_root)
    } else {
        workspace_path.replace('\\', "/")
    };
    if relative.is_empty() {
        None
    } else {
        Some(crate::workspace::normalize_workspace_path(&relative))
    }
}

fn current_timestamp() -> Result<String, FilesError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| FilesError::Failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

fn resolve_status_remote_comparison(
    context: &crate::workspace_init::WorkspaceContext,
    timestamp: &str,
    revision: Option<&str>,
    live_upstream: bool,
    binding: Option<&str>,
) -> Result<Option<Option<Oid>>, FilesError> {
    match revision {
        Some("none") => Ok(Some(None)),
        Some(rev) => {
            if let Some(binding) = binding {
                crate::remote_sync::resolve_remote_tip_with_context(
                    context,
                    timestamp,
                    Some(binding),
                    crate::remote_sync::TipSource::Explicit,
                    false,
                )
                .map_err(|error| FilesError::Failed(error.to_string()))?;
            }
            let oid = context.repository.resolve_commitish(rev).map_err(|error| {
                FilesError::Invalid(format!("cannot resolve revision @{rev}: {error}"))
            })?;
            Ok(Some(Some(oid)))
        }
        None if live_upstream => {
            let resolved = crate::remote_sync::resolve_remote_tip_with_context(
                context,
                timestamp,
                binding,
                crate::remote_sync::TipSource::Fetch,
                false,
            )
            .map_err(|error| FilesError::Failed(error.to_string()))?;
            Ok(Some(resolved.tip))
        }
        None => Ok(None),
    }
}

struct LivePushStatus {
    resolved: crate::remote_sync::ResolvedRemoteTip,
    ahead: usize,
    behind: usize,
}

fn resolve_live_push_status(
    context: &crate::workspace_init::WorkspaceContext,
    timestamp: &str,
    head: Option<Oid>,
    parsed: &FilesStatusArgs,
) -> Result<LivePushStatus, FilesError> {
    let resolved = crate::remote_sync::resolve_remote_tip_with_context(
        context,
        timestamp,
        parsed.binding.as_deref(),
        if parsed.history {
            crate::remote_sync::TipSource::Automatic
        } else {
            crate::remote_sync::TipSource::Push
        },
        parsed.bound_only,
    )
    .map_err(FilesError::Publication)?;
    if resolved.head != head {
        return Err(FilesError::Failed(
            "HEAD changed during file inspection; run 'sd files -s -p' again".to_owned(),
        ));
    }
    let (ahead, behind) = match (head, resolved.tip) {
        (Some(head), Some(tip)) => context
            .repository
            .ahead_behind(head, tip)
            .map_err(|error| FilesError::Failed(error.to_string()))?,
        (Some(head), None) => (
            crate::remote_sync::commit_count_from_root(context, head)
                .map_err(|error| FilesError::Failed(error.to_string()))?,
            0,
        ),
        (None, Some(tip)) => (
            0,
            crate::remote_sync::commit_count_from_root(context, tip)
                .map_err(|e| FilesError::Failed(e.to_string()))?,
        ),
        (None, None) => (0, 0),
    };
    Ok(LivePushStatus {
        resolved,
        ahead,
        behind,
    })
}

fn bytes_equal_ignoring_crlf(left: &[u8], right: &[u8]) -> bool {
    if left == right {
        return true;
    }
    let mut left_index = 0;
    let mut right_index = 0;
    while left_index < left.len() && right_index < right.len() {
        let left_byte = if left[left_index] == b'\r' && left.get(left_index + 1) == Some(&b'\n') {
            left_index += 2;
            b'\n'
        } else {
            let byte = left[left_index];
            left_index += 1;
            byte
        };
        let right_byte =
            if right[right_index] == b'\r' && right.get(right_index + 1) == Some(&b'\n') {
                right_index += 2;
                b'\n'
            } else {
                let byte = right[right_index];
                right_index += 1;
                byte
            };
        if left_byte != right_byte {
            return false;
        }
    }
    left_index == left.len() && right_index == right.len()
}

pub(crate) fn split_path_revision(argument: &str) -> (&str, Option<&str>) {
    match argument.split_once('@') {
        Some((path, "")) => (path, None),
        Some((path, revision)) => (path, Some(revision)),
        None => (argument, None),
    }
}

pub(crate) fn resolve_revision(
    repository: &GitRepository,
    revision: Option<&str>,
) -> Result<Oid, FilesError> {
    match revision {
        Some(revision) => repository.resolve_commitish(revision).map_err(|error| {
            FilesError::Invalid(format!("cannot resolve revision @{revision}: {error}"))
        }),
        None => repository
            .head_commit()
            .map_err(|error| FilesError::Failed(error.to_string())),
    }
}

fn pattern_tree_scope(pattern: &str) -> (Option<&str>, bool) {
    if pattern.is_empty() || pattern.contains("//") {
        return (None, false);
    }
    let first_wildcard = [pattern.find('*'), pattern.find('?'), pattern.find("...")]
        .into_iter()
        .flatten()
        .min();
    let Some(wildcard_index) = first_wildcard else {
        return (Some(pattern), true);
    };
    let (prefix, remainder) = match pattern[..wildcard_index].rfind('/') {
        Some(slash) => (Some(&pattern[..slash]), &pattern[slash + 1..]),
        None => (None, pattern),
    };
    // `?` can match `/` in Soda's JS-compatible glob contract; only single-segment `*`
    // without `/`, `...`, `?`, or `**` is bounded to direct children of `prefix`.
    let direct_children_only = !remainder.contains('/')
        && !remainder.contains("...")
        && !remainder.contains('?')
        && !remainder.contains("**");
    (prefix, direct_children_only)
}

fn matched_tracked_blobs_at(
    repository: &GitRepository,
    commit: Oid,
    patterns: &[String],
) -> Result<Vec<(String, Oid)>, FilesError> {
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut full_tree = false;
    let mut recursive_prefixes: BTreeSet<String> = BTreeSet::new();
    let mut direct_scopes: BTreeSet<Option<String>> = BTreeSet::new();
    for pattern in patterns {
        match pattern_tree_scope(pattern) {
            (None, false) => {
                full_tree = true;
                break;
            }
            (Some(prefix), false) => {
                recursive_prefixes.insert(prefix.to_owned());
            }
            (prefix, true) => {
                direct_scopes.insert(prefix.map(str::to_owned));
            }
        }
    }

    let mut matched: BTreeMap<String, Oid> = BTreeMap::new();
    if full_tree {
        for entry in repository
            .list_tree(commit)
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if entry.kind == Some(ObjectType::Blob)
                && patterns
                    .iter()
                    .any(|pattern| glob_match(pattern, &entry.path))
            {
                matched.insert(entry.path, entry.oid);
            }
        }
        return Ok(matched.into_iter().collect());
    }

    for prefix in &recursive_prefixes {
        for entry in repository
            .list_tree_prefix(commit, Some(prefix), false)
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if entry.kind == Some(ObjectType::Blob)
                && patterns
                    .iter()
                    .any(|pattern| glob_match(pattern, &entry.path))
            {
                matched.insert(entry.path, entry.oid);
            }
        }
    }

    for scope in direct_scopes {
        if let Some(prefix) = scope.as_deref() {
            if recursive_prefixes.contains(prefix) {
                continue;
            }
        }
        for entry in repository
            .list_tree_prefix(commit, scope.as_deref(), true)
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if entry.kind == Some(ObjectType::Blob)
                && patterns
                    .iter()
                    .any(|pattern| glob_match(pattern, &entry.path))
            {
                matched.insert(entry.path, entry.oid);
            }
        }
    }

    Ok(matched.into_iter().collect())
}

pub(crate) fn expand_tracked_blobs_at(
    raw_path: &str,
    commit: Oid,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<Vec<(String, Oid)>, FilesError> {
    let patterns = tracked_path_patterns_at(raw_path, requested_root, repository, commit)?;
    matched_tracked_blobs_at(repository, commit, &patterns)
}

pub(crate) fn expand_tracked_paths_at(
    raw_path: &str,
    commit: Oid,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<Vec<String>, FilesError> {
    Ok(
        expand_tracked_blobs_at(raw_path, commit, repository, requested_root)?
            .into_iter()
            .map(|(path, _)| path)
            .collect(),
    )
}

fn tracked_path_patterns_at(
    raw_path: &str,
    requested_root: &Path,
    repository: &GitRepository,
    commit: Oid,
) -> Result<Vec<String>, FilesError> {
    let repo_root =
        repository.info().worktree.as_ref().ok_or_else(|| {
            FilesError::Failed("the current repository has no worktree".to_owned())
        })?;
    crate::path_policy::resolve_tracked_selector_patterns(
        raw_path,
        repo_root,
        requested_root,
        |relative| matches!(repository.tree_has_directory(commit, relative), Ok(true)),
    )
    .map_err(|error| match error {
        crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
            FilesError::Invalid(message)
        }
        crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
            FilesError::Failed(message)
        }
    })
}

pub(crate) fn repo_relative_literal(
    raw_path: &str,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<String, FilesError> {
    let repo_root =
        repository.info().worktree.as_ref().ok_or_else(|| {
            FilesError::Failed("the current repository has no worktree".to_owned())
        })?;
    crate::path_policy::repo_relative_literal_for_root(raw_path, repo_root, requested_root).map_err(
        |error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                FilesError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                FilesError::Failed(message)
            }
        },
    )
}

pub(crate) use crate::path_policy::glob_match;

#[cfg(test)]
mod tests {
    use super::glob_match;

    #[test]
    fn depot_ellipsis_matches_tree_under_prefix() {
        assert!(
            glob_match("src/...", "src/foo.ts"),
            "src/... must match src/foo.ts"
        );
        assert!(
            glob_match("src/...", "src/bar.ts"),
            "src/... must match src/bar.ts"
        );
        assert!(
            !glob_match("src/...", "README.md"),
            "src/... must not match README.md"
        );
    }

    #[test]
    fn wildcard_width_matches_source_utf16_units() {
        let paths = ["\u{e9}\u{1f980}.txt", "\u{e9}ab.txt", "dir/\u{e9}ab.txt"];
        let matches: Vec<_> = paths
            .into_iter()
            .filter(|path| glob_match("\u{e9}??.txt", path))
            .collect();
        assert_eq!(matches, ["\u{e9}\u{1f980}.txt", "\u{e9}ab.txt"]);
    }

    #[test]
    fn recursive_wildcard_preserves_source_line_terminator_semantics() {
        let paths = ["a\nb.txt", "a\u{2028}b.txt", "ab.txt", "a/b.txt"];
        let recursive: Vec<_> = paths
            .into_iter()
            .filter(|path| glob_match("a...b.txt", path))
            .collect();
        assert_eq!(recursive, ["ab.txt", "a/b.txt"]);
        let single_segment: Vec<_> = paths
            .into_iter()
            .filter(|path| glob_match("a*b.txt", path))
            .collect();
        assert_eq!(single_segment, ["a\nb.txt", "a\u{2028}b.txt", "ab.txt"]);
    }
}
