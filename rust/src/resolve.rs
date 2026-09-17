use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::git_engine::{rel_repo_path, GitRepository};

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
    let [file, flag] = args else {
        return Err(ResolveError::Invalid(
            "usage: resolve <file> -u|-i|-b".to_owned(),
        ));
    };
    let (stage, accepted) = match flag.as_str() {
        "-u" => (2, "current"),
        "-i" => (3, "incoming"),
        "-b" => (1, "base"),
        _ => {
            return Err(ResolveError::Invalid(
                "usage: resolve <file> -u|-i|-b".to_owned(),
            ));
        }
    };

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ResolveError::Failed(error.to_string()))?;
    let repo_root =
        repository.info().worktree.as_deref().ok_or_else(|| {
            ResolveError::Failed("resolve requires a non-bare repository".to_owned())
        })?;
    let relative = if Path::new(file).is_absolute() {
        rel_repo_path(Path::new(file), repo_root)
    } else {
        file.replace('\\', "/")
    };
    if relative.is_empty() || relative == "." || relative.starts_with("../") {
        return Err(ResolveError::Invalid(
            "resolve requires a repository-relative file path".to_owned(),
        ));
    }
    let selected = repository
        .list_index_entries()
        .map_err(|error| ResolveError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| entry.path == relative && (1..=3).contains(&entry.stage))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(ResolveError::Failed(format!(
            "no unresolved index conflict at {relative}"
        )));
    }

    let selected_entry = selected.iter().find(|entry| entry.stage == stage);
    let worktree_path = repo_root.join(&relative);
    match selected_entry {
        Some(entry) => {
            let bytes = repository
                .read_blob(entry.oid)
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
            if let Some(parent) = worktree_path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    ResolveError::Failed(format!(
                        "could not create parent directory for {relative}: {error}"
                    ))
                })?;
            }
            fs::write(&worktree_path, bytes).map_err(|error| {
                ResolveError::Failed(format!("could not write resolved {relative}: {error}"))
            })?;
            repository
                .add_cacheinfo(entry.mode, entry.oid, PathBuf::from(&relative))
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
        }
        None => {
            if worktree_path.exists() {
                fs::remove_file(&worktree_path).map_err(|error| {
                    ResolveError::Failed(format!("could not remove resolved {relative}: {error}"))
                })?;
            }
            repository
                .remove_path(PathBuf::from(&relative))
                .map_err(|error| ResolveError::Failed(error.to_string()))?;
        }
    }

    Ok(json!([{
        "status": "resolved",
        "path": relative,
        "accepted": accepted,
    }]))
}
