use super::*;

pub(super) fn workspace_context(repo_root: &Path) -> Result<WorkspaceContext, CliCommandError> {
    let timestamp = timestamp_now()?;
    let context = cli_workspace(repo_root, timestamp)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    finish_workspace_context_recovery(context)
}

pub(super) fn workspace_context_with_repository_and_barrier(
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<WorkspaceContext, CliCommandError> {
    let timestamp = timestamp_now()?;
    let context = match discovered_repository {
        Some(repository) => {
            crate::workspace_init::cli_workspace_from_repository_with_transaction_barrier(
                repository, timestamp,
            )
        }
        None => crate::workspace_init::cli_workspace_with_transaction_barrier(repo_root, timestamp),
    }
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    finish_workspace_context_recovery(context)
}

fn finish_workspace_context_recovery(
    context: WorkspaceContext,
) -> Result<WorkspaceContext, CliCommandError> {
    let history_path = context.store.undo_history_path();
    let journal_path = history_restore_journal_path(&history_path);
    if journal_path.exists() {
        recover_history_restore(&history_path, context.store.undo_lock_path()).map_err(
            |error| CliCommandError::Failed(format!("undo history recovery failed: {error}")),
        )?;
    }
    let redo_journal_path = redo_retention_journal_path(&history_path);
    if redo_journal_path.exists() {
        recover_redo_retaining_stashes_with_lock(
            &history_path,
            context.store.undo_lock_path(),
            context.store.undo_snapshot_root(),
        )
        .map_err(|error| {
            CliCommandError::Failed(format!("redo retention recovery failed: {error}"))
        })?;
    }
    Ok(context)
}

pub(super) fn timestamp_now() -> Result<String, CliCommandError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CliCommandError::Failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

pub(super) fn repo_relative_argument_preserving_case(
    repo_root: &Path,
    argument: &str,
) -> Result<String, CliCommandError> {
    if argument.trim().is_empty() {
        return Err(CliCommandError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }
    let path = Path::new(argument);
    let relative = if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        argument.replace('\\', "/")
    };
    let normalized = normalize_workspace_path_preserving_case(&relative);
    if normalized.is_empty()
        || normalized == "."
        || normalized.split('/').any(|component| component == "..")
    {
        return Err(CliCommandError::Invalid(format!(
            "path '{argument}' must stay inside the repository"
        )));
    }
    Ok(normalized)
}

pub(super) fn state_relative_path(repo_root: &Path, workspace_path: &str) -> String {
    normalize_workspace_path(&git_relative_path(repo_root, workspace_path))
}

pub(super) fn state_relative_path_preserving_case(
    repo_root: &Path,
    workspace_path: &str,
) -> String {
    normalize_workspace_path_preserving_case(&git_relative_path(repo_root, workspace_path))
}

pub(super) fn collect_git_tree_path_keys(
    repository: &Repository,
    tree: &git2::Tree<'_>,
    prefix: &[u8],
    keys: &mut BTreeSet<Vec<u8>>,
) -> Result<(), git2::Error> {
    for entry in tree.iter() {
        let mut path = prefix.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(entry.name_bytes());
        keys.insert(path.clone());
        if entry.kind() == Some(git2::ObjectType::Tree) {
            let subtree = repository.find_tree(entry.id())?;
            collect_git_tree_path_keys(repository, &subtree, &path, keys)?;
        }
    }
    Ok(())
}

pub(super) fn lifecycle_requires_typed_ownership_guard(args: &[String]) -> bool {
    let Some(command) = args.first().map(String::as_str) else {
        return false;
    };
    match command {
        "pull" | "sync" | "apply" | "undo" | "redo" | "rewind" | "resolve" | "merge" | "abort"
        | "continue" => true,
        "pack" => !args.iter().any(|arg| arg == "-i" || arg == "-v"),
        "shelf" => matches!(args.get(1).map(String::as_str), Some("save" | "restore")),
        "assign" | "chunk" => true,
        _ => false,
    }
}

pub(super) fn reject_history_target_typed_ownership(
    repo_root: &Path,
    args: &[String],
) -> Result<(), CliCommandError> {
    let _sample = crate::perf::sample("runtime:check-ownership");
    let direction = match args.first().map(String::as_str) {
        Some("undo") => HistoryDirection::Undo,
        Some("redo") => HistoryDirection::Redo,
        _ => return Ok(()),
    };
    let (event_id, _dry_run) = parse_history_move_args(&args[1..], direction)?;
    let context = match crate::workspace_init::resolve_diagnostic_repository_context(repo_root) {
        Ok(Some(context)) => context,
        Ok(None) => {
            return Err(CliCommandError::Failed(
                "could not resolve the Soda workspace for history restore".to_owned(),
            ));
        }
        Err(error) => return Err(CliCommandError::Failed(error.to_string())),
    };
    let history_path = context.paths.journal_undo_history_path();
    let history =
        read_history(&history_path).map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan = match prepare_history_restore(&history, direction, &event_id) {
        Ok(plan) => plan,
        Err(crate::undo::HistoryRestorePlanError::History(_)) => return Ok(()),
        Err(error) => return Err(CliCommandError::Failed(error.to_string())),
    };
    let source_snapshot = match direction {
        HistoryDirection::Undo => &plan.operation.after,
        HistoryDirection::Redo => &plan.operation.before,
    };
    let manifest = read_snapshot_manifest(Path::new(&source_snapshot.file))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    assert_snapshot_ownership_supported(Path::new(&source_snapshot.file), &manifest)
        .map_err(CliCommandError::Failed)?;
    Ok(())
}

pub(super) fn matching_git_path_keys(keys: &BTreeSet<Vec<u8>>, folded: &str) -> Vec<Vec<u8>> {
    keys.iter()
        .filter_map(|key| {
            std::str::from_utf8(key)
                .ok()
                .filter(|path| normalize_workspace_path(path) == folded)
                .map(|_| key.clone())
        })
        .collect()
}

pub(super) fn canonicalize_submit_paths(
    context: &WorkspaceContext,
    state: &mut PendingState,
    changelist: &str,
) -> Result<(), CliCommandError> {
    let Some(files) = state
        .changelists
        .get_mut(changelist)
        .map(|value| &mut value.files)
    else {
        return Ok(());
    };
    if files.iter().all(|file| file.action == "move") {
        return Ok(());
    }
    let head = context
        .repository
        .optional_head_commit()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let repository = context.repository.native_repository();
    let head_tree = match head {
        Some(head) => Some(
            repository
                .find_commit(head)
                .and_then(|commit| commit.tree())
                .map_err(|error| CliCommandError::Failed(error.to_string()))?,
        ),
        None => None,
    };
    let canonical_root = fs::canonicalize(&context.repo_root).ok();
    let repo_root = context.repo_root.as_path();
    let exact_adds = crate::parallel::map_ordered(files, |file| {
        if file.action != "add" {
            return false;
        }
        let path = git_relative_path(repo_root, &file.workspace_path);
        canonical_root
            .as_deref()
            .and_then(|root| {
                let canonical_file = fs::canonicalize(repo_root.join(&path)).ok()?;
                if !canonical_file.is_file() {
                    return None;
                }
                canonical_file
                    .strip_prefix(root)
                    .ok()
                    .and_then(Path::to_str)
                    .map(|relative| relative.replace('\\', "/") == path)
            })
            .unwrap_or(false)
    });
    let mut head_paths: Option<Vec<String>> = None;
    let mut worktree_paths: Option<Vec<String>> = None;
    let mut head_keys = None;
    let mut index_keys = None;
    for (file, exact_on_disk) in files.iter_mut().zip(exact_adds) {
        if file.action == "move" {
            continue;
        }
        let path = git_relative_path(&context.repo_root, &file.workspace_path);
        // WHY: Check exact-case path presence in HEAD or on disk before falling back to full tree/status scans.
        if file.action != "add" {
            if head_tree
                .as_ref()
                .and_then(|tree| tree.get_path(Path::new(&path)).ok())
                .is_some_and(|entry| entry.kind() == Some(git2::ObjectType::Blob))
            {
                file.workspace_path = path;
                continue;
            }
        } else if exact_on_disk
            && head_tree
                .as_ref()
                .is_none_or(|tree| tree.get_path(Path::new(&path)).is_err())
            && matches!(repository.is_path_ignored(Path::new(&path)), Ok(false))
        {
            file.workspace_path = path;
            continue;
        }
        if head_paths.is_none() {
            head_paths = Some(match head {
                Some(head) => context
                    .repository
                    .list_tree(head)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?
                    .into_iter()
                    .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
                    .map(|entry| entry.path)
                    .collect::<Vec<_>>(),
                None => Vec::new(),
            });
        }
        if worktree_paths.is_none() {
            let mut options = StatusOptions::new();
            options.include_untracked(true).recurse_untracked_dirs(true);
            let statuses = repository
                .statuses(Some(&mut options))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            worktree_paths = Some(
                statuses
                    .iter()
                    .map(|entry| {
                        entry
                            .path()
                            .map(str::to_owned)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            );
        }
        let head_paths_ref = head_paths.as_deref().unwrap_or(&[]);
        let worktree_paths_ref = worktree_paths.as_deref().unwrap_or(&[]);
        let folded = normalize_workspace_path(&path);
        let candidates = if file.action == "add" {
            worktree_paths_ref
        } else {
            head_paths_ref
        };
        if let Some(exact) = candidates.iter().find(|candidate| **candidate == path) {
            file.workspace_path = git_relative_path(&context.repo_root, &exact.clone());
            continue;
        }
        let mut matches = candidates
            .iter()
            .chain(worktree_paths_ref.iter())
            .filter(|candidate| normalize_workspace_path(candidate) == folded)
            .collect::<std::collections::BTreeSet<_>>();
        let Some(canonical) = matches.pop_first() else {
            if file.action == "add" {
                if head_keys.is_none() && head.is_some() {
                    let head_tree = head_tree.as_ref().ok_or_else(|| {
                        CliCommandError::Failed(
                            "Git HEAD path identities were not loaded".to_owned(),
                        )
                    })?;
                    let mut keys = BTreeSet::new();
                    collect_git_tree_path_keys(repository, head_tree, &[], &mut keys)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    head_keys = Some(keys);
                }
                let matching_head_keys = matching_git_path_keys(
                    head_keys.as_ref().ok_or_else(|| {
                        CliCommandError::Failed(
                            "Git HEAD path identities were not loaded".to_owned(),
                        )
                    })?,
                    &folded,
                );
                if matching_head_keys.len() > 1 {
                    return Err(CliCommandError::Failed(format!(
                        "multiple Git HEAD paths match '{path}'"
                    )));
                }
                if matching_head_keys.len() == 1 {
                    if index_keys.is_none() {
                        let index = repository
                            .index()
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        index_keys = Some(
                            index
                                .iter()
                                .map(|entry| entry.path)
                                .collect::<BTreeSet<_>>(),
                        );
                    }
                    let matching_index_keys = matching_git_path_keys(
                        index_keys.as_ref().ok_or_else(|| {
                            CliCommandError::Failed(
                                "Git index path identities were not loaded".to_owned(),
                            )
                        })?,
                        &folded,
                    );
                    if matching_index_keys.len() > 1 {
                        return Err(CliCommandError::Failed(format!(
                            "multiple Git index paths match '{path}'"
                        )));
                    }
                    if matching_index_keys
                        .first()
                        .is_some_and(|index_key| *index_key != matching_head_keys[0])
                    {
                        return Err(CliCommandError::Failed(format!(
                            "multiple Git paths match '{path}'"
                        )));
                    }
                    let head_files = head_paths_ref
                        .iter()
                        .filter(|candidate| normalize_workspace_path(candidate) == folded)
                        .collect::<std::collections::BTreeSet<_>>();
                    if head_files.len() == 1 {
                        let canonical = *head_files.first().ok_or_else(|| {
                            CliCommandError::Failed(
                                "Git HEAD file identity was not resolved".to_owned(),
                            )
                        })?;
                        let canonical = git_relative_path(&context.repo_root, canonical);
                        let head_bytes = context
                            .repository
                            .read_head_worktree_form(Path::new(&canonical))
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        let worktree_bytes = context
                            .repository
                            .read_worktree_bytes(Path::new(&canonical))
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        if matches!((head_bytes, worktree_bytes), (Some(head), Some(work)) if head == work)
                        {
                            file.workspace_path =
                                git_relative_path(&context.repo_root, &canonical.clone());
                            continue;
                        }
                    }
                }
            }
            return Err(CliCommandError::Failed(format!(
                "Git has no file matching '{path}'"
            )));
        };
        if !matches.is_empty() {
            return Err(CliCommandError::Failed(format!(
                "multiple Git paths match '{path}'"
            )));
        }
        file.workspace_path = canonical.clone();
    }
    Ok(())
}

pub(super) fn git_relative_path(repo_root: &Path, workspace_path: &str) -> String {
    // Git paths keep the opened path's case. Windows pending identity is
    // case-insensitive, but a lowercased Git path is a different tree entry.
    let path = Path::new(workspace_path);
    if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        workspace_path.replace('\\', "/")
    }
}

pub(super) fn prepare_pending_for_history_restore(
    pending: &PendingState,
    repo_root: &Path,
    source_worktree_paths: &[String],
    target_worktree_paths: &[String],
) -> PendingState {
    let mut pending_for_restore = pending.clone();
    for changelist in pending_for_restore.changelists.values_mut() {
        changelist.files.retain_mut(|file| {
            let path = state_relative_path(repo_root, &file.workspace_path);
            let was_in_source = source_worktree_paths
                .iter()
                .any(|source| normalize_workspace_path(source) == path);
            let is_in_target = target_worktree_paths
                .iter()
                .any(|target| normalize_workspace_path(target) == path);
            if file.action == "delete" && is_in_target {
                return false;
            }
            if file.action == "add" && was_in_source && !is_in_target {
                file.action = "delete".to_owned();
            }
            true
        });
    }
    pending_for_restore
}

pub(super) fn opened_entry(
    state: &PendingState,
    repo_root: &Path,
    requested_path: &str,
) -> Option<(String, String, String)> {
    state.changelists.iter().find_map(|(changelist, value)| {
        value.files.iter().find_map(|file| {
            (state_relative_path(repo_root, &file.workspace_path) == requested_path).then(|| {
                (
                    changelist.clone(),
                    file.workspace_path.clone(),
                    file.depot_path.clone(),
                )
            })
        })
    })
}

pub(super) fn reject_native_typed_ownership(
    state: &PendingState,
    allow_resolved_text_revert: bool,
) -> Result<(), CliCommandError> {
    if state.transition.is_some() {
        return Err(CliCommandError::Failed(
            "native typed ownership support is required for native submit and revert: an ownership transition is still pending".to_owned(),
        ));
    }
    if let Some(ownership) = &state.ownership {
        for (path, checkpoint) in ownership {
            let crate::sidecar::OwnershipCheckpoint::Text(text) = checkpoint else {
                return Err(CliCommandError::Failed(format!(
                    "unsupported unresolved-file checkpoint for {path}; resolve its ownership claims with current TypeScript Soda before native submit or revert"
                )));
            };
            let decode = |image: &str| {
                crate::resolution_cache::decode_base64(image).map_err(|error| {
                    CliCommandError::Failed(format!(
                        "unsupported typed text regions for {path}: {error}"
                    ))
                })
            };
            let base = decode(&text.base)?;
            let work = decode(&text.work)?;
            crate::chunks::resolve_typed_ownership_regions(checkpoint, &base, &work).map_err(
                |error| {
                    CliCommandError::Failed(format!(
                        "unsupported typed text regions for {path}: {error}"
                    ))
                },
            )?;
            if allow_resolved_text_revert {
                continue;
            }
        }
        if allow_resolved_text_revert {
            return Ok(());
        }
        let path = ownership
            .keys()
            .next()
            .map_or("<empty ownership>", String::as_str);
        return Err(CliCommandError::Failed(format!(
            "unsupported typed text regions for {path}: native submit and revert undo snapshots cannot preserve ownership checkpoints; keep ownership unchanged and use current TypeScript Soda"
        )));
    }
    Ok(())
}

pub(super) fn reject_native_typed_ownership_before_context(
    repo_root: &Path,
    allow_resolved_text_revert: bool,
) -> Result<(), CliCommandError> {
    let _sample = crate::perf::sample("runtime:check-ownership");
    let worktrees = WorkspacePaths::from_repo_root(repo_root).worktrees_root();
    let entries = match fs::read_dir(worktrees) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(CliCommandError::Failed(format!(
                "cannot inspect pending typed ownership: {error}"
            )));
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                return Err(CliCommandError::Failed(format!(
                    "cannot inspect pending typed ownership: {error}"
                )));
            }
        };
        if !entry
            .file_type()
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false)
        {
            continue;
        }
        let pending_path = entry.path().join("pending.json");
        if !pending_path.is_file() {
            continue;
        }
        let (state, _) = crate::sidecar::read_pending(
            &pending_path,
            crate::workspace::default_pending_state("early typed ownership guard"),
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        reject_native_typed_ownership(&state, allow_resolved_text_revert)?;
    }
    Ok(())
}
