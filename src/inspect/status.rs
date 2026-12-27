use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{Repository, Status, StatusOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::git_engine::{rel_repo_path, repository_from_remote_url, GitRepository};
use crate::sidecar::{self, OpenedFile, PendingState, WorkspaceState, STATE_VERSION};
use crate::workspace::{
    classify_workspace_file, default_pending_state, fold_workspace_path_for_case_comparison,
    normalize_workspace_path, normalize_workspace_path_preserving_case,
};
use crate::workspace_init::read_repo_meta_for_repository;
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum StatusError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for StatusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for StatusError {}

#[derive(Clone, Debug)]
struct NativeFile {
    path: String,
    old_path: Option<String>,
    action: &'static str,
    file_type: String,
    conflicted: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct StatusStreamsState {
    #[serde(default)]
    streams: BTreeMap<String, StatusStreamEntry>,
    #[serde(default)]
    current: BTreeMap<String, String>,
    #[serde(rename = "defaultBranch")]
    default_branch: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct StatusStreamEntry {
    remote: Option<String>,
    #[serde(rename = "remoteBranch")]
    remote_branch: Option<String>,
    pr: Option<StatusPrBinding>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct StatusPrBinding {
    #[serde(rename = "sourceRef")]
    source_ref: Option<String>,
    #[serde(rename = "targetRef")]
    target_ref: Option<String>,
    #[serde(rename = "targetSource")]
    target_source: Option<String>,
    #[serde(rename = "lastSeenRemoteTip")]
    last_seen_remote_tip: Option<String>,
}

#[derive(Serialize)]
struct StatusTokenCounts {
    opened: usize,
    #[serde(rename = "defaultOpened")]
    default_opened: usize,
    changelists: usize,
    added: usize,
    changed: usize,
    deleted: usize,
    #[serde(rename = "staleOpened")]
    stale_opened: usize,
    conflicts: usize,
    shelves: usize,
}

#[derive(Serialize)]
struct StatusStateToken<'a> {
    counts: StatusTokenCounts,
    conflicts: &'a [Value],
    #[serde(rename = "caseCollisions")]
    case_collisions: &'a [Value],
    stream: &'a str,
    remote: &'a str,
    #[serde(rename = "remoteBranch")]
    remote_branch: &'a str,
    #[serde(rename = "prSourceRef")]
    pr_source_ref: &'a str,
    #[serde(rename = "prTargetRef")]
    pr_target_ref: &'a str,
    #[serde(rename = "prTargetSource")]
    pr_target_source: &'a str,
    #[serde(rename = "prLastSeenRemoteTip")]
    pr_last_seen_remote_tip: &'a str,
    #[serde(rename = "blockedSubmit")]
    blocked_submit: &'a [String],
}

#[derive(Serialize)]
struct StatusSnapshotToken<'a> {
    head: &'a str,
    #[serde(rename = "sodaState")]
    soda_state: &'a str,
}

pub(crate) struct StatusRunOutput {
    pub(crate) value: Value,
    pub(crate) has_staged_or_conflicted: bool,
}

pub(crate) struct OpenedStatus {
    pub(crate) files: Vec<Value>,
    pub(crate) conflicts: Vec<Value>,
    pub(crate) diagnostics: Vec<String>,
    pub(crate) has_staged_or_conflicted: bool,
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, StatusError> {
    run_internal(args, requested_root, true, None).map(|output| output.value)
}

pub(crate) fn run_with_repository(
    args: &[String],
    requested_root: &Path,
    discovered: Option<&GitRepository>,
) -> Result<StatusRunOutput, StatusError> {
    run_internal(args, requested_root, true, discovered)
}

#[cfg(test)]
pub(crate) fn run_for_opened(args: &[String], requested_root: &Path) -> Result<Value, StatusError> {
    run_internal(args, requested_root, false, None).map(|output| output.value)
}

pub(crate) fn read_opened_status_scoped(
    discovered: &GitRepository,
    pending: &PendingState,
    workspace: &WorkspacePaths,
    worktree: &str,
    pathspecs: Option<&[String]>,
) -> Result<OpenedStatus, StatusError> {
    let repo_root =
        discovered.info().worktree.clone().ok_or_else(|| {
            StatusError::Failed("the current repository has no worktree".to_owned())
        })?;
    let state = read_state(workspace, worktree);
    let mut diagnostics = Vec::new();
    if let Some(warning) = state.warning {
        diagnostics.push(warning);
    }
    let repository = discovered.native_repository();
    let mut native_diagnostics = Vec::new();
    let (native_files, _phantom_candidates, has_staged_or_conflicted) = read_native_files(
        repository,
        discovered,
        &repo_root,
        pathspecs,
        &mut native_diagnostics,
    )?;
    diagnostics.extend(native_diagnostics);
    diagnostics.extend(
        crate::workspace_ops::edited_chunk_warnings(pending, discovered)
            .map_err(|error| StatusError::Failed(error.to_string()))?,
    );
    let files = project_files(pending, &native_files, &repo_root);
    let carried = crate::conflicts::read_carried_conflicts(&workspace.conflicts_path(worktree))
        .map_err(|error| StatusError::Failed(error.to_string()))?;
    let conflicts = project_conflicts(&native_files, &carried, pending);
    Ok(OpenedStatus {
        files,
        conflicts,
        diagnostics,
        has_staged_or_conflicted,
    })
}

fn run_internal(
    args: &[String],
    requested_root: &Path,
    expose_phantom_health: bool,
    provided_repository: Option<&GitRepository>,
) -> Result<StatusRunOutput, StatusError> {
    let summary_only = match args {
        [] => false,
        [flag] if flag == "-s" => true,
        _ => {
            return Err(StatusError::Invalid("usage: status [-s]".to_owned()));
        }
    };

    let owned_discovered = match provided_repository {
        Some(_) => None,
        None => Some(
            GitRepository::discover(requested_root)
                .map_err(|error| StatusError::Failed(error.to_string()))?,
        ),
    };
    let discovered = provided_repository
        .or(owned_discovered.as_ref())
        .ok_or_else(|| StatusError::Failed("could not discover Git repository".to_owned()))?;
    let repo_root =
        discovered.info().worktree.clone().ok_or_else(|| {
            StatusError::Failed("the current repository has no worktree".to_owned())
        })?;
    let repo_info = discovered.info();
    let worktree = worktree_name(
        repo_info.git_dir.as_path(),
        repo_info.common_git_dir.as_path(),
    );
    let workspace_root = common_repository_root(&repo_info.common_git_dir).ok_or_else(|| {
        StatusError::Failed("repository common git directory has no parent".to_owned())
    })?;
    let workspace = WorkspacePaths::new(workspace_root.join(".sd"));
    let meta = read_repo_meta_for_repository(discovered)
        .map_err(|error| StatusError::Failed(error.to_string()))?;
    let initialized = meta.is_some();
    let pending = read_pending(&workspace, &worktree)?;
    let state = read_state(&workspace, &worktree);
    let streams = read_streams(&workspace)?;
    let stream = streams
        .current
        .get(&worktree)
        .map(String::as_str)
        .unwrap_or("default");
    let binding = streams.streams.get(stream);

    let mut diagnostics = Vec::new();
    if let Some(warning) = state.warning {
        diagnostics.push(warning);
    }

    let repository = discovered.native_repository();
    let mut native_diagnostics = Vec::new();
    let (native_files, phantom_candidates, has_staged_or_conflicted) = read_native_files(
        repository,
        discovered,
        &repo_root,
        None,
        &mut native_diagnostics,
    )?;
    if expose_phantom_health && initialized && !summary_only && !phantom_candidates.is_empty() {
        let candidate_refs: Vec<&str> = phantom_candidates.iter().map(String::as_str).collect();
        match crate::reconcile::phantom_dirty_paths_for_candidates(discovered, &candidate_refs) {
            Ok(paths) if !paths.is_empty() => diagnostics.push(format!(
                "Git reports unchanged path(s) as modified from stale index metadata: {}; `sd sync` will refresh them, or run `sd doctor fix` now",
                paths.join(", ")
            )),
            Ok(_) => {}
            Err(error) => {
                diagnostics.push(format!(
                    "could not inspect phantom worktree health: {error}"
                ));
            }
        }
    }
    diagnostics.extend(native_diagnostics);
    diagnostics.extend(
        crate::workspace_ops::edited_chunk_warnings(&pending, discovered)
            .map_err(|error| StatusError::Failed(error.to_string()))?,
    );
    let head = repo_info.head.clone().unwrap_or_default();
    let branch = repo_info
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .unwrap_or_default()
        .to_owned();
    let attached_ref = repo_info
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .map(str::to_owned);
    let default_branch = streams
        .default_branch
        .as_deref()
        .or(attached_ref.as_deref());
    let inherited_binding = if initialized
        && stream == crate::stream::DEFAULT_STREAM
        && binding.is_none_or(|entry| entry.remote.is_none() && entry.remote_branch.is_none())
    {
        crate::stream::default_remote_binding(discovered, default_branch)
            .map_err(|error| StatusError::Failed(error.to_string()))?
    } else {
        None
    };
    let default_branch = default_branch.unwrap_or("main");
    let remote = binding
        .and_then(|entry| entry.remote.as_deref())
        .or_else(|| {
            inherited_binding
                .as_ref()
                .map(|(remote, _)| remote.as_str())
        })
        .unwrap_or("");
    let remote_branch = binding
        .and_then(|entry| entry.remote_branch.as_deref())
        .or_else(|| {
            inherited_binding
                .as_ref()
                .map(|(_, branch)| branch.as_str())
        })
        .unwrap_or("");
    let remote_info = read_remote_info(
        repository,
        &branch,
        initialized.then_some((remote, remote_branch)),
    )?;
    let files = project_files(&pending, &native_files, &repo_root);
    let carried = crate::conflicts::read_carried_conflicts(&workspace.conflicts_path(&worktree))
        .map_err(|error| StatusError::Failed(error.to_string()))?;
    let conflicts = project_conflicts(&native_files, &carried, &pending);
    let index_collision_groups = discovered.index_case_collision_groups().unwrap_or_default();
    let case_collisions = case_collisions(&files, index_collision_groups);
    let default_opened = if initialized {
        files
            .iter()
            .filter(|file| file["cl"].as_str() == Some("default"))
            .count()
    } else {
        files.len()
    };
    let stale_opened = pending
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .filter(|file| {
            let path = workspace_path(&repo_root, &file.workspace_path);
            file.action != "delete"
                && file.action != crate::workspace::UNTRACK_ACTION
                && !repo_root.join(path).exists()
        })
        .count();
    let (added, changed, deleted) = count_actions(&files);
    let shelves = count_shelves(&workspace)?;
    let changelists = if initialized {
        files
            .iter()
            .filter_map(|file| file["cl"].as_str())
            .collect::<BTreeSet<_>>()
            .len()
    } else if !files.is_empty() {
        1
    } else {
        0
    };
    let blocked_submit = blocked_submit_changelists(&pending);
    let pr = binding.and_then(|entry| entry.pr.as_ref());
    let pr_source_ref = pr
        .and_then(|value| value.source_ref.as_deref())
        .unwrap_or("");
    let pr_target_ref = pr
        .and_then(|value| value.target_ref.as_deref())
        .unwrap_or("");
    let pr_target_source = pr
        .and_then(|value| value.target_source.as_deref())
        .unwrap_or("");
    let pr_last_seen_remote_tip = pr
        .and_then(|value| value.last_seen_remote_tip.as_deref())
        .unwrap_or("");
    let soda_state_token = sha256_serialized(&StatusStateToken {
        counts: StatusTokenCounts {
            opened: files.len(),
            default_opened,
            changelists,
            added,
            changed,
            deleted,
            stale_opened,
            conflicts: conflicts.len(),
            shelves,
        },
        conflicts: &conflicts,
        case_collisions: &case_collisions,
        stream,
        remote,
        remote_branch,
        pr_source_ref,
        pr_target_ref,
        pr_target_source,
        pr_last_seen_remote_tip,
        blocked_submit: &blocked_submit,
    })?;
    let snapshot_token = sha256_serialized(&StatusSnapshotToken {
        head: &head,
        soda_state: &soda_state_token,
    })?;
    let display_repo_root = display_path(&repo_root);
    let display_workspace_root = display_path(&workspace_root);
    let main_repo = json!({
        "root": display_workspace_root,
        "name": workspace_root.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        "repository": remote_info.repository.clone(),
        "remoteUrl": remote_info.remote_url.clone(),
    });
    let summary = json!({
        "repoRoot": display_repo_root,
        "worktree": worktree,
        "initialized": initialized,
        "branch": branch,
        "stream": stream,
        "defaultBranch": default_branch,
        "identity": stream,
        "streamIdentity": stream,
        "attachedRef": attached_ref,
        "remote": remote,
        "remoteBranch": remote_branch,
        "head": head,
        "upstream": remote_info.upstream,
        "remoteUrl": remote_info.remote_url,
        "repository": remote_info.repository,
        "mainRepo": main_repo,
        "ahead": remote_info.ahead,
        "behind": remote_info.behind,
        "clean": files.is_empty() && conflicts.is_empty() && case_collisions.is_empty(),
        "changelists": changelists,
        "defaultOpened": default_opened,
        "staleOpened": stale_opened,
        "opened": files.len(),
        "added": added,
        "changed": changed,
        "deleted": deleted,
        "conflicts": conflicts.len(),
        "shelves": shelves,
        "snapshotToken": snapshot_token,
        "sodaStateToken": soda_state_token,
    });

    let value = if summary_only {
        json!({ "summary": summary })
    } else if initialized {
        let home_dir = crate::config::platform_home_dir()
            .map_err(|error| StatusError::Failed(error.to_string()))?;
        let sidequests = crate::sidequest_query::list_for_repository(discovered, &home_dir)
            .map_err(|error| StatusError::Failed(error.to_string()))?;
        json!({
            "summary": summary,
            "files": files,
            "conflicts": conflicts,
            "caseCollisions": case_collisions,
            "diagnostics": diagnostics,
            "sidequests": sidequests,
        })
    } else {
        json!({
            "summary": summary,
            "files": files,
            "conflicts": conflicts,
            "diagnostics": diagnostics,
            "sidequests": Vec::<Value>::new(),
        })
    };
    Ok(StatusRunOutput {
        value,
        has_staged_or_conflicted,
    })
}

#[derive(Debug, Default)]
struct RemoteInfo {
    upstream: String,
    remote_url: Option<String>,
    repository: Option<String>,
    ahead: usize,
    behind: usize,
}

fn read_remote_info(
    repository: &Repository,
    branch: &str,
    stream_binding: Option<(&str, &str)>,
) -> Result<RemoteInfo, StatusError> {
    let _sample = crate::perf::sample("status:remote-info");
    let (remote, remote_branch) = match stream_binding {
        Some((remote, remote_branch)) => (remote.to_owned(), remote_branch.to_owned()),
        None => {
            let config = repository.config().map_err(|error| {
                StatusError::Failed(format!("could not read repository config: {error}"))
            })?;
            let branch_remote_key = format!("branch.{branch}.remote");
            let branch_merge_key = format!("branch.{branch}.merge");
            let configured_remote = if branch.is_empty() {
                None
            } else {
                config.get_string(&branch_remote_key).ok()
            };
            let configured_merge = if branch.is_empty() {
                None
            } else {
                config.get_string(&branch_merge_key).ok()
            };
            let remote = configured_remote
                .filter(|value| !value.is_empty() && value != ".")
                .or_else(|| {
                    repository
                        .find_remote("origin")
                        .ok()
                        .map(|_| "origin".to_owned())
                })
                .unwrap_or_default();
            let branch = configured_merge
                .as_deref()
                .and_then(|value| value.strip_prefix("refs/heads/"))
                .unwrap_or_default()
                .to_owned();
            (remote, branch)
        }
    };
    let remote_reference = if remote.is_empty() || remote_branch.is_empty() {
        None
    } else {
        Some(format!("refs/remotes/{remote}/{remote_branch}"))
    };
    let upstream_oid = remote_reference
        .as_deref()
        .and_then(|name| repository.find_reference(name).ok())
        .and_then(|reference| reference.target());
    let upstream = upstream_oid
        .map(|target| target.to_string())
        .unwrap_or_default();
    let remote_url = if remote.is_empty() {
        None
    } else {
        repository
            .find_remote(&remote)
            .ok()
            .and_then(|remote| remote.url().ok().map(str::to_owned))
    };
    let repository_name = repository_from_remote_url(remote_url.as_deref());
    let (ahead, behind) = match (
        repository
            .head()
            .ok()
            .and_then(|reference| reference.target()),
        upstream_oid,
    ) {
        (Some(head), Some(upstream)) => repository
            .graph_ahead_behind(head, upstream)
            .unwrap_or((0, 0)),
        _ => (0, 0),
    };
    Ok(RemoteInfo {
        upstream,
        remote_url,
        repository: repository_name,
        ahead,
        behind,
    })
}

pub(crate) fn read_pending(
    workspace: &WorkspacePaths,
    worktree: &str,
) -> Result<PendingState, StatusError> {
    sidecar::read_pending(
        &workspace.pending_path(worktree),
        default_pending_state(String::new()),
    )
    .map(|(state, _)| state)
    .map_err(|error| StatusError::Failed(error.to_string()))
}

fn read_streams(workspace: &WorkspacePaths) -> Result<StatusStreamsState, StatusError> {
    let path = workspace.streams_path();
    match fs::read_to_string(&path) {
        Ok(contents) => serde_json::from_str(&contents).map_err(|error| {
            StatusError::Failed(format!(
                "could not parse stream state {}: {error}",
                path.display()
            ))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(StatusStreamsState::default())
        }
        Err(error) => Err(StatusError::Failed(format!(
            "could not read stream state {}: {error}",
            path.display()
        ))),
    }
}

fn blocked_submit_changelists(pending: &PendingState) -> Vec<String> {
    pending
        .changelists
        .iter()
        .filter(|(_, changelist)| {
            changelist.blocks.as_ref().is_some_and(|blocks| {
                blocks
                    .iter()
                    .any(|block| block.op.eq_ignore_ascii_case("submit"))
            })
        })
        .map(|(name, _)| name.clone())
        .collect()
}

fn read_state(workspace: &WorkspacePaths, worktree: &str) -> sidecar::LenientRead<WorkspaceState> {
    sidecar::read_state(
        &workspace.state_path(worktree),
        WorkspaceState {
            version: STATE_VERSION,
            last_known_head: None,
            last_reconcile_at: None,
            stale_checkout: None,
        },
    )
}

fn read_native_files(
    repository: &Repository,
    git_repository: &GitRepository,
    repo_root: &Path,
    pathspecs: Option<&[String]>,
    diagnostics: &mut Vec<String>,
) -> Result<(Vec<NativeFile>, Vec<String>, bool), StatusError> {
    let _sample = crate::perf::sample("git:status");
    let scoped = pathspecs.filter(|specs| !specs.is_empty());
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true);
    if let Some(specs) = scoped {
        options.disable_pathspec_match(true);
        for spec in specs {
            options.pathspec(spec);
        }
    }
    let fast_repo = if scoped.is_some() {
        None
    } else {
        git_repository
            .open_fast_clean_status_repository()
            .map_err(|error| {
                StatusError::Failed(format!("could not read worktree status: {error}"))
            })?
    };
    if fast_repo.is_some() {
        options.no_refresh(true);
    }
    let status_repository = fast_repo.as_ref().unwrap_or(repository);
    let statuses = status_repository
        .statuses(Some(&mut options))
        .map_err(|error| StatusError::Failed(format!("could not read worktree status: {error}")))?;
    if scoped.is_some()
        && statuses.iter().any(|entry| {
            let s = entry.status();
            s.intersects(Status::WT_NEW | Status::INDEX_NEW)
                && !s.intersects(Status::WT_RENAMED | Status::INDEX_RENAMED)
        })
    {
        /* WHY: A newly created path inside the scoped subtree may be the destination of a
        cross-directory native rename whose deleted source sits outside the pathspec. */
        return read_native_files(repository, git_repository, repo_root, None, diagnostics);
    }
    let mut files = Vec::new();
    let mut phantom_candidates = Vec::new();
    let mut has_staged_or_conflicted = false;
    let mut normalizer = git_repository.worktree_status_normalizer();
    for entry in statuses.iter() {
        let raw_status = entry.status();
        if raw_status.intersects(
            Status::INDEX_NEW
                | Status::INDEX_MODIFIED
                | Status::INDEX_DELETED
                | Status::INDEX_RENAMED
                | Status::INDEX_TYPECHANGE
                | Status::CONFLICTED,
        ) {
            has_staged_or_conflicted = true;
        }
        let old_path = if raw_status.intersects(Status::INDEX_RENAMED | Status::WT_RENAMED) {
            let delta = if raw_status.contains(Status::WT_RENAMED) {
                entry.index_to_workdir()
            } else {
                entry.head_to_index()
            };
            delta
                .and_then(|delta| delta.old_file().path().map(Path::to_path_buf))
                .and_then(|path| path.to_str().map(str::to_owned))
                .map(|path| normalize_workspace_path_preserving_case(&path))
        } else {
            None
        };
        let path = if raw_status.intersects(Status::WT_RENAMED | Status::INDEX_RENAMED) {
            let delta = if raw_status.contains(Status::WT_RENAMED) {
                entry.index_to_workdir()
            } else {
                entry.head_to_index()
            };
            delta
                .and_then(|delta| delta.new_file().path().map(Path::to_path_buf))
                .and_then(|path| path.to_str().map(str::to_owned))
                .ok_or_else(|| "Git rename destination is missing or is not UTF-8".to_owned())
        } else {
            entry
                .path()
                .map(str::to_owned)
                .map_err(|error| error.to_string())
        };
        let path = match path {
            Ok(path) => path,
            Err(error) => {
                diagnostics.push(format!("could not read Git worktree path: {error}"));
                continue;
            }
        };
        let path = normalize_workspace_path_preserving_case(&path);
        if is_workspace_path(&path) {
            continue;
        }
        if crate::git_engine::is_nested_repository_entry(&path) {
            diagnostics.push(format!(
                "{path} is a separate Git repository. Soda does not track its files. Pull, merge, and unsubmit stop until .gitignore lists it."
            ));
            continue;
        }
        if raw_status.contains(Status::WT_MODIFIED)
            && !raw_status.intersects(
                Status::INDEX_NEW
                    | Status::INDEX_MODIFIED
                    | Status::INDEX_DELETED
                    | Status::INDEX_RENAMED
                    | Status::INDEX_TYPECHANGE
                    | Status::WT_NEW
                    | Status::WT_DELETED
                    | Status::WT_RENAMED
                    | Status::WT_TYPECHANGE
                    | Status::CONFLICTED,
            )
        {
            phantom_candidates.push(path.clone());
        }
        let status = normalizer
            .normalize(Path::new(&path), raw_status)
            .map_err(|error| {
                StatusError::Failed(format!(
                    "could not normalize worktree status for {path}: {error}"
                ))
            })?;
        if status.is_empty() {
            continue;
        }
        if let Some(issue) = crate::git_engine::staged_index_issue(status) {
            diagnostics.push(crate::git_engine::staged_index_detail(&path, issue));
        }
        let file_type = if status.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
            String::new()
        } else {
            let full_path = repo_root.join(&path);
            match fs::symlink_metadata(&full_path) {
                Ok(metadata) if metadata.file_type().is_symlink() => "symlink".to_owned(),
                Ok(metadata) if metadata.file_type().is_file() => "unknown".to_owned(),
                Ok(_) => match classify_workspace_file(&full_path) {
                    Ok(file_type) => file_type.to_string(),
                    Err(error) => {
                        diagnostics.push(format!("could not classify {path}: {error}"));
                        String::new()
                    }
                },
                Err(error) => {
                    diagnostics.push(format!("could not classify {path}: {error}"));
                    String::new()
                }
            }
        };
        files.push(NativeFile {
            path,
            old_path,
            action: native_action(status),
            file_type,
            conflicted: status.contains(Status::CONFLICTED),
        });
    }
    normalizer.finish().map_err(|error| {
        StatusError::Failed(format!("could not normalize worktree status: {error}"))
    })?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok((files, phantom_candidates, has_staged_or_conflicted))
}

fn native_action(status: Status) -> &'static str {
    if status.intersects(Status::INDEX_RENAMED | Status::WT_RENAMED) {
        "move"
    } else if status.intersects(Status::INDEX_NEW | Status::WT_NEW) {
        "add"
    } else if status.intersects(Status::INDEX_DELETED | Status::WT_DELETED) {
        "delete"
    } else {
        "edit"
    }
}

fn project_files(
    pending: &PendingState,
    native_files: &[NativeFile],
    repo_root: &Path,
) -> Vec<Value> {
    let _sample = crate::perf::sample("status:project-files");
    let mut files_by_path = BTreeMap::new();
    let mut suppressed_native_exact = HashSet::new();
    let mut suppressed_native_folded = HashSet::new();
    let pending_count: usize = pending
        .changelists
        .values()
        .map(|value| value.files.len())
        .sum();
    let mut pending_by_exact: HashMap<String, (&str, &OpenedFile)> =
        HashMap::with_capacity(pending_count);
    let mut pending_by_normalized: HashMap<String, (&str, &OpenedFile)> =
        HashMap::with_capacity(pending_count);

    // Project pending move entries directly so pure case-only renames on case-insensitive
    // filesystems appear as one move record without duplicate delete/add or case collisions.
    for (changelist, value) in &pending.changelists {
        for opened in &value.files {
            let exact_path = workspace_path_preserving_case(repo_root, &opened.workspace_path);
            let normalized_path = workspace_path(repo_root, &opened.workspace_path);
            pending_by_exact
                .entry(exact_path.clone())
                .or_insert((changelist.as_str(), opened));
            pending_by_normalized
                .entry(normalized_path.clone())
                .or_insert((changelist.as_str(), opened));
            if opened.action != "move" {
                continue;
            }
            let Some(moved_from_raw) = opened.moved_from.as_deref() else {
                continue;
            };
            let new_path = exact_path;
            let old_path = workspace_path_preserving_case(repo_root, moved_from_raw);
            suppressed_native_exact.insert(new_path.clone());
            suppressed_native_exact.insert(old_path.clone());
            suppressed_native_exact.insert(normalized_path);
            suppressed_native_exact.insert(workspace_path(repo_root, moved_from_raw));
            if fold_workspace_path_for_case_comparison(&new_path)
                == fold_workspace_path_for_case_comparison(&old_path)
            {
                suppressed_native_folded.insert(fold_workspace_path_for_case_comparison(&new_path));
            }
            let prefer_existing = files_by_path
                .get(&new_path)
                .is_some_and(|existing: &Value| {
                    existing["cl"].as_str() != Some("default") || changelist == "default"
                });
            if prefer_existing {
                continue;
            }
            let file_type = if opened.file_type.is_empty() {
                "text"
            } else {
                opened.file_type.as_str()
            };
            files_by_path.insert(
                new_path.clone(),
                json!({
                    "cl": changelist,
                    "action": "move",
                    "path": new_path,
                    "oldPath": old_path,
                    "type": file_type,
                    "auto": opened.auto.unwrap_or(false),
                }),
            );
        }
    }

    for (changelist, value) in &pending.changelists {
        for opened in &value.files {
            if opened.action != crate::workspace::UNTRACK_ACTION {
                continue;
            }
            let path = workspace_path_preserving_case(repo_root, &opened.workspace_path);
            suppressed_native_exact.insert(path.clone());
            suppressed_native_exact.insert(workspace_path(repo_root, &opened.workspace_path));
            let file_type = if opened.file_type.is_empty() {
                "text"
            } else {
                opened.file_type.as_str()
            };
            files_by_path.insert(
                path.clone(),
                json!({
                    "cl": changelist,
                    "action": "delete",
                    "keepLocal": true,
                    "path": path,
                    "type": file_type,
                    "auto": opened.auto.unwrap_or(false),
                }),
            );
        }
    }

    let mut folded_native_counts = HashMap::<String, usize>::with_capacity(native_files.len());
    for file in native_files {
        *folded_native_counts
            .entry(fold_workspace_path_for_case_comparison(&file.path))
            .or_insert(0) += 1;
    }

    for file in native_files {
        let folded_path = fold_workspace_path_for_case_comparison(&file.path);
        if suppressed_native_exact.contains(&file.path)
            || suppressed_native_folded.contains(&folded_path)
        {
            continue;
        }
        let has_case_sibling = folded_native_counts.get(&folded_path).copied().unwrap_or(0) > 1;
        let pending_file = pending_by_exact.get(&file.path).copied().or_else(|| {
            if has_case_sibling {
                return None;
            }
            let normalized_file_path = normalize_workspace_path(&file.path);
            pending_by_normalized.get(&normalized_file_path).copied()
        });
        let (changelist, file_type, auto) = pending_file.map_or_else(
            || ("default", project_native_file_type(&file.file_type), true),
            |(changelist, opened)| {
                (
                    changelist,
                    if opened.file_type.is_empty() {
                        project_native_file_type(&file.file_type)
                    } else {
                        opened.file_type.as_str()
                    },
                    opened.auto.unwrap_or(false),
                )
            },
        );
        let mut record = json!({
            "cl": changelist,
            "action": file.action,
            "path": file.path,
            "type": file_type,
            "auto": auto,
        });
        if let Some(ref old_path) = file.old_path {
            record["oldPath"] = json!(old_path);
        }
        files_by_path.insert(file.path.clone(), record);
    }
    let mut files: Vec<Value> = files_by_path.into_values().collect();
    files.sort_by(|left, right| {
        left["cl"]
            .as_str()
            .unwrap_or_default()
            .cmp(right["cl"].as_str().unwrap_or_default())
            .then_with(|| {
                left["path"]
                    .as_str()
                    .unwrap_or_default()
                    .cmp(right["path"].as_str().unwrap_or_default())
            })
    });
    files
}

fn project_native_file_type(file_type: &str) -> &'static str {
    match file_type {
        "" => "",
        "symlink" => "symlink",
        _ => "unknown",
    }
}

fn project_conflicts(
    native_files: &[NativeFile],
    carried: &[crate::conflicts::CarriedConflict],
    pending: &PendingState,
) -> Vec<Value> {
    let mut conflicts: BTreeMap<_, _> = native_files
        .iter()
        .filter(|file| file.conflicted)
        .map(|file| (file.path.clone(), json!({ "path": file.path })))
        .collect();
    for conflict in carried {
        conflicts.insert(
            conflict.path.clone(),
            json!({
                "path": conflict.path,
                "cls": crate::conflicts::conflict_owners(pending, conflict),
            }),
        );
    }
    conflicts.into_values().collect()
}

fn case_collisions(
    files: &[Value],
    index_collision_groups: Vec<(String, BTreeSet<String>)>,
) -> Vec<Value> {
    let _sample = crate::perf::sample("status:case-collisions");
    let mut paths_by_folded = BTreeMap::<String, BTreeSet<String>>::new();
    for file in files {
        if let Some(path) = file["path"].as_str() {
            paths_by_folded
                .entry(fold_workspace_path_for_case_comparison(path))
                .or_default()
                .insert(path.to_owned());
        }
    }
    // WHY: Index entries are grouped separately before merging so an in-flight case-only
    // `sd move` (one index entry plus one pending move) does not false-positive as a collision.
    for (folded, paths) in index_collision_groups {
        if paths.len() > 1 {
            paths_by_folded.entry(folded).or_default().extend(paths);
        }
    }
    paths_by_folded
        .into_values()
        .filter(|paths| paths.len() > 1)
        .map(|paths| Value::Array(paths.into_iter().map(Value::String).collect()))
        .collect()
}

fn count_shelves(workspace: &WorkspacePaths) -> Result<usize, StatusError> {
    crate::shelf_manifest::read_manifest(workspace)
        .map(|manifest| manifest.shelves.len())
        .map_err(|error| StatusError::Failed(error.to_string()))
}

fn count_actions(files: &[Value]) -> (usize, usize, usize) {
    let mut added = 0;
    let mut changed = 0;
    let mut deleted = 0;
    for file in files {
        match file["action"].as_str().unwrap_or_default() {
            "add" => added += 1,
            "delete" => deleted += 1,
            _ => changed += 1,
        }
    }
    (added, changed, deleted)
}

pub(crate) fn format_display_path(raw: &str, windows: bool) -> String {
    let mut value = raw.to_owned();
    if windows {
        value = value.replace('/', "\\");
        while value.len() > 3 && value.ends_with('\\') {
            value.pop();
        }
    } else {
        while value.len() > 1 && value.ends_with('/') {
            value.pop();
        }
    }
    value
}

fn display_path(path: &Path) -> String {
    format_display_path(&path.to_string_lossy(), cfg!(windows))
}

fn workspace_path(repo_root: &Path, path: &str) -> String {
    let path = Path::new(path);
    let relative = if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        path.to_string_lossy().into_owned()
    };
    normalize_workspace_path(&relative)
}

fn workspace_path_preserving_case(repo_root: &Path, path: &str) -> String {
    let path = Path::new(path);
    let relative = if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        path.to_string_lossy().into_owned()
    };
    normalize_workspace_path_preserving_case(&relative)
}

fn is_workspace_path(path: &str) -> bool {
    let folded = normalize_workspace_path(path);
    folded == ".sd" || folded.starts_with(".sd/")
}

fn worktree_name(git_dir: &Path, common_git_dir: &Path) -> String {
    if git_dir == common_git_dir {
        "main".to_owned()
    } else {
        git_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("main")
            .to_owned()
    }
}

fn common_repository_root(common_git_dir: &Path) -> Option<PathBuf> {
    common_git_dir.parent().map(Path::to_path_buf)
}

fn sha256_serialized<T: Serialize>(value: &T) -> Result<String, StatusError> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        StatusError::Failed(format!("could not serialize status token: {error}"))
    })?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;

    fn status_file_types_fixture() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/status_file_types.json"))
            .required("parse status file-types fixture")
    }

    #[test]
    fn status_file_types_native_projection_matches_fixture() {
        let fixture = status_file_types_fixture();
        let native = &fixture["native"];

        assert_eq!(
            project_native_file_type("text"),
            native["regularText"].as_str().expect("native text fixture")
        );
        assert_eq!(
            project_native_file_type("binary"),
            native["regularBinary"]
                .as_str()
                .expect("native binary fixture")
        );
        assert_eq!(
            project_native_file_type("symlink"),
            native["symlink"].as_str().expect("native symlink fixture")
        );
        assert_eq!(
            project_native_file_type(""),
            native["delete"].as_str().expect("native delete fixture")
        );
    }

    #[test]
    fn carried_conflict_projection_uses_live_owners_and_merges_native_paths() {
        let mut pending: PendingState = serde_json::from_value(json!({
            "version": 2,
            "changelists": {
                "moved": {
                    "description": "",
                    "createdAt": "fixture",
                    "updatedAt": "fixture",
                    "files": [{
                        "workspacePath": "tracked.txt",
                        "depotPath": "//depot/tracked.txt",
                        "action": "edit",
                        "type": "text",
                        "haveRev": "fixture",
                        "openedAt": "fixture"
                    }]
                }
            }
        }))
        .required("pending owner fixture");
        let carried = vec![serde_json::from_value(json!({
            "path": "tracked.txt",
            "cls": ["recorded"]
        }))
        .required("carried conflict fixture")];
        let native = ["tracked.txt", "index-only.txt"].map(|path| NativeFile {
            path: path.to_owned(),
            old_path: None,
            action: "edit",
            file_type: "text".to_owned(),
            conflicted: true,
        });

        assert_eq!(
            project_conflicts(&native, &carried, &pending),
            vec![
                json!({ "path": "index-only.txt" }),
                json!({ "path": "tracked.txt", "cls": ["moved"] })
            ]
        );
        pending.changelists.clear();
        assert_eq!(
            project_conflicts(&[], &carried, &pending),
            vec![json!({ "path": "tracked.txt", "cls": ["recorded"] })]
        );
    }

    #[test]
    fn shelf_count_uses_manifest_not_directory_entries() {
        let workspace = WorkspacePaths::new(
            std::env::temp_dir().join(format!("soda-rs-status-shelves-{}", uuid::Uuid::new_v4())),
        );
        fs::create_dir_all(workspace.shelves_root()).required("shelves root");
        fs::write(
            workspace.shelf_manifest_path(),
            "{\n  \"formatVersion\": 1,\n  \"shelves\": {}\n}\n",
        )
        .required("empty manifest");
        fs::write(workspace.shelves_root().join("junk.txt"), b"not a shelf").required("junk entry");

        let count = count_shelves(&workspace).required("empty manifest counts");

        assert_eq!(count, 0);
        fs::remove_dir_all(workspace.root()).required("cleanup");
    }

    fn snapshot_tree_bytes(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let rel = path.strip_prefix(base).unwrap_or(&path).to_path_buf();
                if path.is_dir() {
                    walk(base, &path, out);
                } else if let Ok(bytes) = fs::read(&path) {
                    out.insert(rel, bytes);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    #[test]
    fn status_summary_and_opened_do_not_mutate_git_index_or_sd_on_stale_stat_cache() {
        let root =
            std::env::temp_dir().join(format!("soda-rs-status-readonly-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create status readonly root");

        let repository = Repository::init(&root).required("init git repo");
        fs::write(root.join("tracked.txt"), b"hello\n").required("write tracked file");
        let mut index = repository.index().required("open index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage tracked file");
        let tree_id = index.write_tree().required("write tree");
        index.write().required("write index");
        let tree = repository.find_tree(tree_id).required("find tree");
        let signature = git2::Signature::now("Test", "test@example.invalid").required("sig");
        repository
            .commit(Some("HEAD"), &signature, &signature, "init", &tree, &[])
            .required("commit");
        drop(tree);

        // Initialize `.sd/` metadata so `status` treats the workspace as initialized.
        crate::workspace_init::initialize_workspace(&root, "2026-11-30T00:00:00Z")
            .required("initialize workspace");

        // Clear the index stat cache entry to simulate stale index stat metadata.
        let blob_id = repository.blob(b"hello\n").required("create tracked blob");
        let stale_entry = git2::IndexEntry {
            ctime: git2::IndexTime::new(0, 0),
            mtime: git2::IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
            file_size: 0,
            id: blob_id,
            flags: 0,
            flags_extended: 0,
            path: b"tracked.txt".to_vec(),
        };
        index.add(&stale_entry).required("write stale index entry");
        index.write().required("persist stale index");
        drop(index);
        drop(repository);

        let index_path = root.join(".git").join("index");
        let index_before = fs::read(&index_path).required("read index before");
        let sd_before = snapshot_tree_bytes(&root.join(".sd"));

        let full = run(&[], &root).required("run status");
        let summary = run(&["-s".to_owned()], &root).required("run status -s");
        let _opened = run_for_opened(&[], &root).required("run opened");

        assert_eq!(
            fs::read(&index_path).required("read index after"),
            index_before,
            "status / status -s / opened must not mutate .git/index"
        );
        assert_eq!(
            snapshot_tree_bytes(&root.join(".sd")),
            sd_before,
            "status / status -s / opened must not mutate .sd/"
        );
        assert_eq!(summary["summary"]["head"], full["summary"]["head"]);
        let rediscovered = GitRepository::discover(&root).required("rediscover repo");
        assert_eq!(
            rediscovered
                .missing_index_stat_paths()
                .required("missing index stat paths"),
            vec!["tracked.txt".to_owned()],
            "status / status -s / opened must leave missing stat cache untouched for doctor/sync"
        );

        fs::remove_dir_all(&root).required("cleanup");
    }

    #[test]
    fn status_preserves_exact_case_and_reports_case_collisions() {
        let root = std::env::temp_dir().join(format!(
            "soda-rs-status-case-collision-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).required("create status case collision root");

        let repository = Repository::init(&root).required("init git repo");
        let upper_blob = repository.blob(b"upper\n").required("create upper blob");
        let lower_blob = repository.blob(b"lower\n").required("create lower blob");
        let mut builder = repository.treebuilder(None).required("create treebuilder");
        builder
            .insert("Foo.txt", upper_blob, 0o100644)
            .required("insert Foo.txt");
        builder
            .insert("foo.txt", lower_blob, 0o100644)
            .required("insert foo.txt");
        let tree_id = builder.write().required("write colliding tree");
        drop(builder);
        let tree = repository.find_tree(tree_id).required("find tree");
        let signature = git2::Signature::now("Test", "test@example.invalid").required("sig");
        repository
            .commit(Some("HEAD"), &signature, &signature, "init", &tree, &[])
            .required("commit colliding tree");
        let mut index = repository.index().required("open index");
        index.read_tree(&tree).required("read colliding tree");
        index.write().required("write colliding index");
        drop(index);
        drop(tree);
        drop(repository);

        // Write differing worktree content so both colliding index entries appear dirty.
        fs::write(root.join("Foo.txt"), b"changed\n").required("write worktree content");
        crate::workspace_init::initialize_workspace(&root, "2026-11-30T00:00:00Z")
            .required("initialize workspace");

        let status = run(&[], &root).required("run status on colliding repo");
        assert_eq!(
            status["caseCollisions"],
            json!([["Foo.txt", "foo.txt"]]),
            "status must report both original case-colliding spellings: {status}"
        );
        let paths: Vec<&str> = status["files"]
            .as_array()
            .required("status files array")
            .iter()
            .filter_map(|entry| entry["path"].as_str())
            .collect();
        assert!(
            paths.contains(&"Foo.txt") && paths.contains(&"foo.txt"),
            "status.files must preserve exact Git spellings for both siblings, got: {paths:?}"
        );

        fs::remove_dir_all(&root).required("cleanup");
    }

    #[test]
    fn status_scales_with_many_opened_and_dirty_files() {
        let root =
            std::env::temp_dir().join(format!("soda-rs-status-scale-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create scale root");

        let repository = Repository::init(&root).required("init git repo");
        let mut index = repository.index().required("open index");
        let file_count = 1000usize;
        for index_num in 0..file_count {
            let rel = format!("dir{:02}/file_{index_num:04}.txt", index_num % 20);
            let full = root.join(&rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).required("create parent");
            }
            fs::write(&full, format!("base {index_num}\n")).required("write base file");
            index.add_path(Path::new(&rel)).required("add file");
        }
        let tree_id = index.write_tree().required("write tree");
        index.write().required("write index");
        let tree = repository.find_tree(tree_id).required("find tree");
        let signature = git2::Signature::now("Test", "test@example.invalid").required("sig");
        let head = repository
            .commit(Some("HEAD"), &signature, &signature, "init", &tree, &[])
            .required("commit");
        drop(tree);
        drop(index);
        drop(repository);

        crate::workspace_init::initialize_workspace(&root, "2026-11-30T00:00:00Z")
            .required("initialize workspace");

        let paths = WorkspacePaths::new(root.join(".sd"));
        let discovered = GitRepository::discover(&root).required("discover");
        let worktree = worktree_name(
            discovered.info().git_dir.as_path(),
            discovered.info().common_git_dir.as_path(),
        );
        let mut pending = default_pending_state("2026-11-30T00:00:00Z".to_owned());
        for cl_index in 0..10usize {
            let cl_name = if cl_index == 0 {
                "default".to_owned()
            } else {
                format!("cl-{cl_index}")
            };
            pending.changelists.entry(cl_name).or_insert_with(|| {
                crate::sidecar::PendingChangelist {
                    description: String::new(),
                    files: Vec::new(),
                    created_at: "2026-11-30T00:00:00Z".to_owned(),
                    updated_at: "2026-11-30T00:00:00Z".to_owned(),
                    blocks: None,
                }
            });
        }
        for index_num in 0..file_count {
            let rel = format!("dir{:02}/file_{index_num:04}.txt", index_num % 20);
            fs::write(root.join(&rel), format!("edited {index_num}\n")).required("edit file");
            let cl_name = if index_num % 10 == 0 {
                "default".to_owned()
            } else {
                format!("cl-{}", index_num % 10)
            };
            pending
                .changelists
                .get_mut(&cl_name)
                .required("cl exists")
                .files
                .push(crate::sidecar::OpenedFile {
                    depot_path: format!("//depot/{rel}"),
                    workspace_path: rel,
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: head.to_string(),
                    opened_at: "2026-11-30T00:00:00Z".to_owned(),
                    auto: Some(false),
                    moved_from: None,
                });
        }
        sidecar::write_pending(&paths.pending_path(&worktree), &pending).required("write pending");

        let summary = run(&["-s".to_owned()], &root).required("run summary status on 1000 files");
        assert_eq!(summary["summary"]["changelists"], 10);

        let status = run(&[], &root).required("run status on 1000 dirty files");
        let files = status["files"].as_array().required("files array");
        assert_eq!(files.len(), file_count);
        assert_eq!(status["summary"]["changelists"], 10);

        let single_diff = crate::diff::run(&["dir00/file_0000.txt".to_owned()], &root)
            .required("run single-file diff on 1000 dirty files");
        assert_eq!(
            single_diff
                .as_array()
                .required("diff array")
                .iter()
                .filter(|record| record["kind"] == "file")
                .count(),
            1
        );

        let cl_diff = crate::diff::run(&["-c".to_owned(), "cl-1".to_owned()], &root)
            .required("run named-cl diff on 1000 dirty files");
        assert_eq!(
            cl_diff
                .as_array()
                .required("cl diff array")
                .iter()
                .filter(|record| record["kind"] == "file")
                .count(),
            100
        );

        fs::remove_dir_all(&root).required("cleanup");
    }

    #[test]
    fn format_display_path_strips_trailing_separators_on_both_platforms() {
        assert_eq!(format_display_path("/tmp/repo/", false), "/tmp/repo");
        assert_eq!(format_display_path("/tmp/repo///", false), "/tmp/repo");
        assert_eq!(format_display_path("/", false), "/");
        assert_eq!(format_display_path("C:/repo/", true), r"C:\repo");
        assert_eq!(format_display_path(r"C:\", true), r"C:\");
    }
}
