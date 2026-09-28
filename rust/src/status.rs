use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{Repository, Status, StatusOptions};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::git_engine::{rel_repo_path, repository_from_remote_url, GitRepository};
use crate::sidecar::{self, PendingState, WorkspaceState, STATE_VERSION};
use crate::workspace::{classify_workspace_file, default_pending_state, normalize_workspace_path};
use crate::workspace_init::read_repo_meta;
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
    action: &'static str,
    file_type: String,
    conflicted: bool,
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, StatusError> {
    let summary_only = match args {
        [] => false,
        [flag] if flag == "--summary" => true,
        _ => {
            return Err(StatusError::Invalid("usage: status [--summary]".to_owned()));
        }
    };

    let discovered = GitRepository::discover(requested_root)
        .map_err(|error| StatusError::Failed(error.to_string()))?;
    let repo_root =
        discovered.info().worktree.clone().ok_or_else(|| {
            StatusError::Failed("the current repository has no worktree".to_owned())
        })?;
    let repository = Repository::open(&repo_root)
        .map_err(|error| StatusError::Failed(format!("could not open repository: {error}")))?;
    let repo_info = discovered.info();
    let worktree = worktree_name(
        repo_info.git_dir.as_path(),
        repo_info.common_git_dir.as_path(),
    );
    let workspace_root = common_repository_root(&repo_info.common_git_dir).ok_or_else(|| {
        StatusError::Failed("repository common git directory has no parent".to_owned())
    })?;
    let workspace = WorkspacePaths::new(workspace_root.join(".sd"));
    let meta =
        read_repo_meta(&repo_root).map_err(|error| StatusError::Failed(error.to_string()))?;
    let pending = read_pending(&workspace, &worktree)?;
    let state = read_state(&workspace, &worktree);

    let mut diagnostics = Vec::new();
    if let Some(warning) = state.warning {
        diagnostics.push(warning);
    }

    let phantom_paths = crate::reconcile::phantom_dirty_paths(&discovered)
        .map_err(|error| StatusError::Failed(error.to_string()))?;
    let native_files = read_native_files(&repository, &repo_root, &mut diagnostics)?
        .into_iter()
        .filter(|file| !phantom_paths.contains(&file.path))
        .collect::<Vec<_>>();
    let head = repo_info.head.clone().unwrap_or_default();
    let branch = repo_info
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .unwrap_or_default()
        .to_owned();
    let attached_ref = repo_info.head_name.clone().unwrap_or_default();
    let remote_info = read_remote_info(&repository, &branch)?;
    let files = project_files(&pending, &native_files, &repo_root);
    let conflicts = project_conflicts(&native_files);
    let case_collisions = case_collisions(&files);
    let initialized = meta.is_some();
    let default_opened = if initialized {
        pending
            .changelists
            .get("default")
            .map_or(0, |changelist| changelist.files.len())
    } else {
        files.len()
    };
    let stale_opened = pending
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .filter(|file| {
            let path = workspace_path(&repo_root, &file.workspace_path);
            !repo_root.join(path).exists()
        })
        .count();
    let (added, changed, deleted) = count_actions(&files);
    let shelves = count_shelves(&workspace);
    let state_input = json!({
        "meta": meta.clone(),
        "pending": pending.clone(),
        "state": state.value,
    });
    let snapshot_input = json!({
        "head": head.clone(),
        "upstream": remote_info.upstream.clone(),
        "files": files.clone(),
        "conflicts": conflicts.clone(),
        "caseCollisions": case_collisions.clone(),
    });
    let snapshot_token = sha256_json(&snapshot_input)?;
    let soda_state_token = sha256_json(&state_input)?;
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
        "stream": "main",
        "defaultBranch": remote_info.default_branch,
        "identity": if initialized {
            meta.as_ref().map_or("main", |value| value.repo_id.as_str())
        } else {
            "main"
        },
        "streamIdentity": "main",
        "attachedRef": attached_ref,
        "remote": remote_info.remote,
        "remoteBranch": remote_info.remote_branch,
        "head": head,
        "upstream": remote_info.upstream,
        "remoteUrl": remote_info.remote_url,
        "repository": remote_info.repository,
        "mainRepo": main_repo,
        "ahead": remote_info.ahead,
        "behind": remote_info.behind,
        "clean": files.is_empty() && conflicts.is_empty(),
        "changelists": if initialized {
            pending.changelists.len()
        } else if !files.is_empty() {
            1
        } else {
            0
        },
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

    if summary_only {
        Ok(json!({ "summary": summary }))
    } else {
        Ok(json!({
            "summary": summary,
            "files": files,
            "conflicts": conflicts,
            "caseCollisions": case_collisions,
            "diagnostics": diagnostics,
        }))
    }
}

#[derive(Debug, Default)]
struct RemoteInfo {
    remote: String,
    remote_branch: String,
    upstream: String,
    remote_url: String,
    repository: String,
    default_branch: String,
    ahead: usize,
    behind: usize,
}

fn read_remote_info(repository: &Repository, branch: &str) -> Result<RemoteInfo, StatusError> {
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
    let remote_branch = configured_merge
        .as_deref()
        .and_then(|value| value.strip_prefix("refs/heads/"))
        .unwrap_or_default()
        .to_owned();
    let remote_reference = if remote.is_empty() || remote_branch.is_empty() {
        None
    } else {
        Some(format!("refs/remotes/{remote}/{remote_branch}"))
    };
    let upstream = remote_reference
        .as_deref()
        .and_then(|name| repository.find_reference(name).ok())
        .and_then(|reference| reference.target())
        .map(|target| target.to_string())
        .unwrap_or_default();
    let remote_url = if remote.is_empty() {
        String::new()
    } else {
        repository
            .find_remote(&remote)
            .ok()
            .and_then(|remote| remote.url().ok().map(str::to_owned))
            .unwrap_or_default()
    };
    let repository_name = repository_from_remote_url(if remote_url.is_empty() {
        None
    } else {
        Some(remote_url.as_str())
    })
    .unwrap_or_default();
    let default_branch = remote_default_branch(repository, &remote);
    let (ahead, behind) = match (
        repository
            .head()
            .ok()
            .and_then(|reference| reference.target()),
        remote_reference
            .as_deref()
            .and_then(|name| repository.find_reference(name).ok())
            .and_then(|reference| reference.target()),
    ) {
        (Some(head), Some(upstream)) => repository
            .graph_ahead_behind(head, upstream)
            .unwrap_or((0, 0)),
        _ => (0, 0),
    };
    Ok(RemoteInfo {
        remote,
        remote_branch,
        upstream,
        remote_url,
        repository: repository_name,
        default_branch,
        ahead,
        behind,
    })
}

fn remote_default_branch(repository: &Repository, remote: &str) -> String {
    if remote.is_empty() {
        return String::new();
    }
    let reference_name = format!("refs/remotes/{remote}/HEAD");
    repository
        .find_reference(&reference_name)
        .ok()
        .and_then(|reference| {
            reference
                .symbolic_target()
                .ok()
                .flatten()
                .map(str::to_owned)
        })
        .and_then(|target| {
            target
                .strip_prefix(&format!("refs/remotes/{remote}/"))
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

fn read_pending(workspace: &WorkspacePaths, worktree: &str) -> Result<PendingState, StatusError> {
    sidecar::read_pending(
        &workspace.pending_path(worktree),
        default_pending_state(String::new()),
    )
    .map(|(state, _)| state)
    .map_err(|error| StatusError::Failed(error.to_string()))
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
    repo_root: &Path,
    diagnostics: &mut Vec<String>,
) -> Result<Vec<NativeFile>, StatusError> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true);
    let statuses = repository
        .statuses(Some(&mut options))
        .map_err(|error| StatusError::Failed(format!("could not read worktree status: {error}")))?;
    let mut files = Vec::new();
    for entry in statuses.iter() {
        let path = match entry.path() {
            Ok(path) => path,
            Err(error) => {
                diagnostics.push(format!("could not read Git worktree path: {error}"));
                continue;
            }
        };
        let path = normalize_workspace_path(path);
        if is_workspace_path(&path) {
            continue;
        }
        let status = entry.status();
        let file_type = if status.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
            String::new()
        } else {
            match classify_workspace_file(repo_root.join(&path)) {
                Ok(file_type) => file_type.to_string(),
                Err(error) => {
                    diagnostics.push(format!("could not classify {path}: {error}"));
                    String::new()
                }
            }
        };
        files.push(NativeFile {
            path,
            action: native_action(status),
            file_type,
            conflicted: status.contains(Status::CONFLICTED),
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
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
    let mut files_by_path = BTreeMap::new();
    for (changelist, value) in &pending.changelists {
        for file in &value.files {
            let path = workspace_path(repo_root, &file.workspace_path);
            files_by_path.entry(path.clone()).or_insert_with(|| {
                json!({
                    "cl": changelist,
                    "action": file.action,
                    "path": path,
                    "type": file.file_type,
                    "auto": file.auto.unwrap_or(false),
                })
            });
        }
    }
    for file in native_files {
        files_by_path.entry(file.path.clone()).or_insert_with(|| {
            json!({
                "cl": "default",
                "action": file.action,
                "path": file.path,
                "type": file.file_type,
                "auto": true,
            })
        });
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

fn project_conflicts(native_files: &[NativeFile]) -> Vec<Value> {
    native_files
        .iter()
        .filter(|file| file.conflicted)
        .map(|file| json!({ "path": file.path }))
        .collect()
}

fn case_collisions(files: &[Value]) -> Vec<Value> {
    let mut paths_by_folded = BTreeMap::<String, BTreeSet<String>>::new();
    for file in files {
        if let Some(path) = file["path"].as_str() {
            paths_by_folded
                .entry(path.to_lowercase())
                .or_default()
                .insert(path.to_owned());
        }
    }
    paths_by_folded
        .into_values()
        .filter(|paths| paths.len() > 1)
        .map(|paths| Value::Array(paths.into_iter().map(Value::String).collect()))
        .collect()
}

fn count_shelves(workspace: &WorkspacePaths) -> usize {
    fs::read_dir(workspace.shelves_root())
        .map(|entries| entries.filter_map(Result::ok).count())
        .unwrap_or(0)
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

fn display_path(path: &Path) -> String {
    let mut value = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        value = value.replace('/', "\\");
        while value.len() > 3 && value.ends_with('\\') {
            value.pop();
        }
    }
    value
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

fn is_workspace_path(path: &str) -> bool {
    path == ".sd" || path.starts_with(".sd/")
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

fn sha256_json(value: &Value) -> Result<String, StatusError> {
    let canonical = canonical_json(value);
    let bytes = serde_json::to_vec(&canonical).map_err(|error| {
        StatusError::Failed(format!("could not serialize status token: {error}"))
    })?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.iter().map(canonical_json).collect()),
        Value::Object(object) => {
            let mut sorted = Map::new();
            let mut entries: Vec<_> = object.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            for (key, value) in entries {
                sorted.insert(key.clone(), canonical_json(value));
            }
            Value::Object(sorted)
        }
        value => value.clone(),
    }
}
