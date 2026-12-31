//! `sd abort` for a conflict whose records cannot be read: an older version wrote them, or they are
//! damaged. Without this, no command can leave the conflict.

use super::*;

use crate::transaction_markers::valid_relative_path;

/// Clears the records after a backup. Returns `None` if the records are readable, so that the
/// caller can report the real reason why the abort failed.
///
/// INVARIANT: Files change only if the merge record names them and HEAD is still the commit that
/// the merge started from. In all other cases the caller's edits can be in any file.
pub(super) fn abort(
    context: &WorkspaceContext,
    paths: &WorkspacePaths,
) -> Result<Option<Value>, MergeError> {
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let conflict_path = paths.conflicts_path(&context.worktree);
    let transaction = read_bytes(&transaction_path)?;
    let conflicts = read_bytes(&conflict_path)?;
    let reason = match (
        read_merge_transaction(&transaction_path),
        conflicts::read_conflict_store(&conflict_path),
    ) {
        (Err(error), _) => error,
        (_, Err(error)) => error.to_string(),
        (Ok(Some(_)), Ok((_, false))) => "the conflict list is missing".to_owned(),
        _ => return Ok(None),
    };

    let repository = &context.repository;
    let head = repository.head_commit()?;
    let restored = transaction
        .as_deref()
        .and_then(|bytes| changed_by_merge(repository, bytes, head));
    let backup = backup_directory(paths)?;
    for (name, bytes) in [
        ("merge-transaction.json", &transaction),
        ("conflicts.json", &conflicts),
    ] {
        if let Some(bytes) = bytes {
            write_backup(&backup.join("records").join(name), bytes)?;
        }
    }
    for path in restored.iter().flatten() {
        back_up_file(
            &context.repo_root.join(path),
            &backup.join("files").join(path),
        )?;
    }
    for path in restored.iter().flatten() {
        if repository.tree_path(head, Path::new(path))?.is_some() {
            repository.restore_worktree_paths_at(head, &[path])?;
        } else {
            remove_worktree_path(&context.repo_root.join(path))?;
        }
    }
    if transaction.is_some() || !repository.conflicted_index_paths()?.is_empty() {
        repository.reset_index_to_tree_incremental(repository.commit_tree_id(head)?)?;
    }
    for reference in repository.list_references("refs/worktree/soda-replay/")? {
        repository.delete_reference(&reference.name, reference.target)?;
    }
    let check = match restored {
        Some(_) => Vec::new(),
        None => changed_files(repository)?,
    };
    // The merge record goes last, so that an interrupted abort can run again.
    conflicts::write_conflict_store(&conflict_path, Vec::new())
        .map_err(|error| MergeError::Failed(error.to_string()))?;
    if transaction.is_some() {
        fs::remove_file(&transaction_path).map_err(|error| failed(&transaction_path, &error))?;
    }
    Ok(Some(json!([{
        "status": "aborted",
        "reason": reason,
        "backup": backup.to_string_lossy(),
        "restored": restored.unwrap_or_default(),
        "check": check,
    }])))
}

/// Returns the files that the merge wrote, or `None` if the record does not prove them.
fn changed_by_merge(
    repository: &GitRepository,
    transaction: &[u8],
    head: Oid,
) -> Option<Vec<String>> {
    let record: Value = serde_json::from_slice(transaction).ok()?;
    let text = |key: &str| record.get(key)?.as_str();
    // Older versions wrote `currentCommit`.
    if text("mineCommit").or_else(|| text("currentCommit"))? != head.to_string() {
        return None;
    }
    let mut files = BTreeSet::new();
    for path in record.get("conflictPaths")?.as_array()? {
        files.insert(path.as_str()?.to_owned());
    }
    if let Some(accepted) = record.get("resolutionPaths") {
        for path in accepted.as_array()? {
            files.insert(path.as_str()?.to_owned());
        }
    }
    // A replay writes only its conflicts to the worktree. All other merges write each file that
    // differs between HEAD and the recorded merge tree.
    if record.get("replay").is_none_or(Value::is_null) {
        let merged = Oid::from_str(text("partialTree")?).ok()?;
        files.extend(repository.paths_changed_in_tree(head, merged).ok()?);
    }
    (!files.is_empty() && files.iter().all(|path| is_user_file(path)))
        .then(|| files.into_iter().collect())
}

fn is_user_file(path: &str) -> bool {
    let first = path.split(['/', '\\']).next().unwrap_or_default();
    valid_relative_path(path)
        && ![".git", ".sd"]
            .iter()
            .any(|name| first.eq_ignore_ascii_case(name))
}

fn changed_files(repository: &GitRepository) -> Result<Vec<String>, MergeError> {
    Ok(repository
        .worktree_status()?
        .into_iter()
        .filter(|entry| !entry.ignored)
        .map(|entry| entry.path)
        .collect())
}

fn backup_directory(paths: &WorkspacePaths) -> Result<PathBuf, MergeError> {
    let directory = paths
        .aborted_conflicts_root()
        .join(Uuid::new_v4().to_string());
    fs::create_dir_all(&directory).map_err(|error| failed(&directory, &error))?;
    Ok(directory)
}

fn back_up_file(source: &Path, target: &Path) -> Result<(), MergeError> {
    match fs::symlink_metadata(source) {
        Ok(metadata) if metadata.is_symlink() => {
            let link = fs::read_link(source).map_err(|error| failed(source, &error))?;
            write_backup(target, link.to_string_lossy().as_bytes())
        }
        Ok(metadata) if metadata.is_file() => match read_bytes(source)? {
            Some(bytes) => write_backup(target, &bytes),
            None => Ok(()),
        },
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failed(source, &error)),
    }
}

fn write_backup(target: &Path, bytes: &[u8]) -> Result<(), MergeError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| failed(parent, &error))?;
    }
    fs::write(target, bytes).map_err(|error| failed(target, &error))
}

/// A file that exists but cannot be opened is not damaged, so that error stops the abort.
fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, MergeError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(path, &error)),
    }
}

fn failed(path: &Path, error: &std::io::Error) -> MergeError {
    MergeError::Failed(format!("could not abort at {}: {error}", path.display()))
}
