use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::conflicts::{self, CarriedConflict, CarriedConflictStore};
use crate::git_engine::{rel_repo_path, GitFileMode, GitRepository};
use crate::locks::{self, GuardedError};
use crate::resolution_cache;
use crate::sidecar;
use crate::workspace_init::cli_workspace;
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum ResolveError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ResolveError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, ResolveError> {
    let request = parse_request(args)?;
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let repo_root =
        repository.info().worktree.as_deref().ok_or_else(|| {
            ResolveError::Failed("resolve requires a non-bare repository".to_owned())
        })?;
    let relative = if Path::new(&request.file).is_absolute() {
        rel_repo_path(Path::new(&request.file), repo_root)
    } else {
        request.file.replace('\\', "/")
    };
    if relative.is_empty() || relative == "." || relative.starts_with("../") {
        return Err(ResolveError::Invalid(
            "resolve requires a repository-relative file path".to_owned(),
        ));
    }

    let workspace_root = repo_root.join(".sd");
    if workspace_root.exists() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ResolveError::Failed("system clock is before Unix epoch".to_owned()))?
            .as_millis()
            .to_string();
        let context = cli_workspace(requested_root, timestamp)
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
        let paths = WorkspacePaths::new(context.store.workspace_root());
        let conflict_path = paths.conflicts_path(&context.worktree);
        let lock_path = context.store.lock_path();
        return run_locked(&lock_path, || {
            let (store, existed) = conflicts::read_conflict_store(&conflict_path)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            resolve_locked(
                ResolveExecution {
                    repository: &repository,
                    repo_root,
                    request: &request,
                    relative: &relative,
                    conflict_path: Some(&conflict_path),
                    cache_paths: Some(&paths),
                },
                store,
                existed,
            )
        });
    }

    resolve_locked(
        ResolveExecution {
            repository: &repository,
            repo_root,
            request: &request,
            relative: &relative,
            conflict_path: None,
            cache_paths: None,
        },
        CarriedConflictStore {
            version: conflicts::CONFLICTS_VERSION,
            conflicts: Vec::new(),
        },
        false,
    )
}

fn run_locked<T, F>(lock_path: &Path, operation: F) -> Result<T, ResolveError>
where
    F: FnOnce() -> Result<T, ResolveError>,
{
    match locks::run_guarded(lock_path, locks::LockOptions::default(), operation) {
        Ok(value) => Ok(value),
        Err(GuardedError::Operation(error)) => Err(error),
        Err(error) => Err(ResolveError::Failed(error.to_string())),
    }
}

struct ResolveExecution<'a> {
    repository: &'a GitRepository,
    repo_root: &'a Path,
    request: &'a ResolveRequest,
    relative: &'a str,
    conflict_path: Option<&'a Path>,
    cache_paths: Option<&'a WorkspacePaths>,
}

fn resolve_locked(
    execution: ResolveExecution<'_>,
    mut store: CarriedConflictStore,
    existed: bool,
) -> Result<Value, ResolveError> {
    let ResolveExecution {
        repository,
        repo_root,
        request,
        relative,
        conflict_path,
        cache_paths,
    } = execution;
    let record = store
        .conflicts
        .iter()
        .find(|conflict| conflict.path == relative)
        .cloned();

    let entries = repository
        .list_index_entries()
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let unresolved = entries
        .iter()
        .any(|entry| entry.path == relative && (1..=3).contains(&entry.stage));
    if !unresolved {
        return Err(ResolveError::Failed(format!(
            "no unresolved index conflict at {relative}"
        )));
    }

    let (accepted, resolved_bytes, resolved_mode) = match &request.choice {
        Choice::Worktree => {
            let bytes = repository
                .read_worktree_bytes(relative)
                .map_err(|error| ResolveError::Failed(error.to_string()))?
                .ok_or_else(|| {
                    ResolveError::Failed(format!(
                        "cannot resolve missing worktree file {relative} without a delete choice"
                    ))
                })?;
            if contains_conflict_marker(&bytes) {
                return Err(ResolveError::Failed(format!(
                    "conflict markers remain in {relative}; edit them before resolving"
                )));
            }
            let mode = mode_from_worktree(repository, relative)?;
            repository
                .add_worktree_path(relative, mode)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            ("worktree".to_owned(), Some(bytes), Some(mode))
        }
        Choice::Current | Choice::Incoming | Choice::Base | Choice::Reference(_) => {
            let stage = selected_stage(&request.choice, record.as_ref());
            if stage == 0 {
                return Err(ResolveError::Invalid(format!(
                    "reference is not a side of conflict {relative}"
                )));
            }
            let selected = entries
                .iter()
                .find(|entry| entry.path == relative && entry.stage == stage);
            match selected {
                Some(entry) => {
                    let bytes = repository
                        .read_blob(entry.oid)
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
                    let path = repo_root.join(relative);
                    write_resolved_file(&path, &bytes, entry.mode)?;
                    repository
                        .add_cacheinfo(entry.mode, entry.oid, PathBuf::from(&relative))
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
                    (
                        choice_name(&request.choice, record.as_ref()),
                        Some(bytes),
                        Some(entry.mode),
                    )
                }
                None => {
                    let path = repo_root.join(relative);
                    remove_resolved_file(&path)?;
                    repository
                        .remove_path(PathBuf::from(&relative))
                        .map_err(|error| ResolveError::Failed(error.to_string()))?;
                    (choice_name(&request.choice, record.as_ref()), None, None)
                }
            }
        }
    };

    if let Some(paths) = cache_paths {
        let provenance = if accepted == "worktree" {
            accepted.clone()
        } else {
            format!("take-ref:{accepted}")
        };
        resolution_cache::record_whole_file_resolution(
            paths,
            record
                .as_ref()
                .and_then(|conflict| conflict.triple_hash.as_deref()),
            resolved_bytes.as_deref(),
            resolved_mode,
            &provenance,
        )
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }

    if existed {
        store.conflicts.retain(|conflict| conflict.path != relative);
        sidecar::write_json_atomic(
            conflict_path.ok_or_else(|| {
                ResolveError::Failed("conflict sidecar path is unavailable".to_owned())
            })?,
            &store,
        )
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }

    let remaining_stages = repository
        .list_index_entries()
        .map_err(|error| ResolveError::Failed(error.to_string()))?
        .into_iter()
        .any(|entry| entry.path == relative && (1..=3).contains(&entry.stage));
    if remaining_stages {
        return Err(ResolveError::Failed(format!(
            "could not clear unresolved index stages for {relative}"
        )));
    }

    Ok(json!([{
        "status": "resolved",
        "path": relative,
        "accepted": accepted,
    }]))
}

#[derive(Debug)]
struct ResolveRequest {
    file: String,
    choice: Choice,
}

#[derive(Debug)]
enum Choice {
    Worktree,
    Current,
    Incoming,
    Base,
    Reference(String),
}

fn parse_request(args: &[String]) -> Result<ResolveRequest, ResolveError> {
    let usage = "usage: resolve <file> [-u|-i|-b|-a <ref>]";
    let Some(file) = args.first() else {
        return Err(ResolveError::Invalid(usage.to_owned()));
    };
    let choice = match args {
        [_] => Choice::Worktree,
        [_, flag] => match flag.as_str() {
            "-u" => Choice::Current,
            "-i" => Choice::Incoming,
            "-b" => Choice::Base,
            _ => return Err(ResolveError::Invalid(usage.to_owned())),
        },
        [_, flag, value] if flag == "-a" && !value.trim().is_empty() => {
            Choice::Reference(value.clone())
        }
        _ => return Err(ResolveError::Invalid(usage.to_owned())),
    };
    Ok(ResolveRequest {
        file: file.clone(),
        choice,
    })
}

fn choice_name(choice: &Choice, record: Option<&CarriedConflict>) -> String {
    match choice {
        Choice::Current => "current".to_owned(),
        Choice::Incoming => "incoming".to_owned(),
        Choice::Base => "base".to_owned(),
        Choice::Reference(reference) => {
            if record.and_then(|value| value.current_ref.as_deref()) == Some(reference.as_str()) {
                "current".to_owned()
            } else {
                "incoming".to_owned()
            }
        }
        Choice::Worktree => "worktree".to_owned(),
    }
}

fn selected_stage(choice: &Choice, record: Option<&CarriedConflict>) -> i32 {
    match choice {
        Choice::Current => 2,
        Choice::Incoming => 3,
        Choice::Base => 1,
        Choice::Reference(reference) => {
            if record.and_then(|value| value.current_ref.as_deref()) == Some(reference.as_str()) {
                2
            } else if record.and_then(|value| value.other_ref.as_deref())
                == Some(reference.as_str())
            {
                3
            } else {
                0
            }
        }
        Choice::Worktree => 0,
    }
}

fn mode_from_worktree(repository: &GitRepository, path: &str) -> Result<i32, ResolveError> {
    match repository
        .read_worktree_file_mode(path)
        .map_err(|error| ResolveError::Failed(error.to_string()))?
    {
        GitFileMode::Regular => Ok(0o100644),
        GitFileMode::Executable => Ok(0o100755),
        GitFileMode::Symlink => Ok(0o120000),
        GitFileMode::Directory | GitFileMode::Missing => Err(ResolveError::Failed(format!(
            "resolve requires a regular worktree file: {path}"
        ))),
    }
}

fn write_resolved_file(path: &Path, bytes: &[u8], mode: i32) -> Result<(), ResolveError> {
    #[cfg(not(unix))]
    let _ = mode;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| ResolveError::Failed(format!("could not create parent: {error}")))?;
    }
    fs::write(path, bytes)
        .map_err(|error| ResolveError::Failed(format!("could not write resolved file: {error}")))?;
    #[cfg(unix)]
    if mode == 0o100755 {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)
            .map_err(|error| ResolveError::Failed(error.to_string()))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions)
            .map_err(|error| ResolveError::Failed(error.to_string()))?;
    }
    Ok(())
}

fn remove_resolved_file(path: &Path) -> Result<(), ResolveError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
    .map_err(|error| ResolveError::Failed(format!("could not remove resolved file: {error}")))
}

fn contains_conflict_marker(bytes: &[u8]) -> bool {
    bytes
        .windows(7)
        .any(|window| matches!(window, b"<<<<<<<" | b"=======" | b">>>>>>>"))
}
