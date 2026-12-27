use super::*;

pub(super) fn run_change(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let name = match args {
        [name] => name.as_str(),
        [command, name] if command == "delete" => {
            let context = workspace_context(repo_root)?;
            let timestamp = timestamp_now()?;
            context
                .store
                .delete_changelist(name, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            return Ok(json!([{ "cl": name, "action": "deleted" }]));
        }
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: change <name> | change delete <cl>".to_owned(),
            ));
        }
    };
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let action = if state.changelists.contains_key(name) {
        "exists"
    } else {
        context
            .store
            .create_changelist(name, "", &timestamp)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        "created"
    };
    Ok(json!([{ "cl": name, "action": action }]))
}

pub(super) fn run_reword(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    const USAGE: &str =
        "usage: reword [HEAD] -d <description> | reword -c <changelist> -d <description>";

    match args {
        [description_flag, description] if description_flag == "-d" => {
            let repository = GitRepository::discover(repo_root)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let rewritten = repository
                .reword_head_commit(description)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            Ok(json!([{
                "commit": "HEAD",
                "oid": rewritten.to_string(),
                "description": description
            }]))
        }
        [commitish, description_flag, description] if description_flag == "-d" => {
            if commitish == "HEAD" {
                let repository = GitRepository::discover(repo_root)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                let rewritten = repository
                    .reword_head_commit(description)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                Ok(json!([{
                    "commit": "HEAD",
                    "oid": rewritten.to_string(),
                    "description": description
                }]))
            } else if commitish == "-c" || commitish == "-d" {
                Err(CliCommandError::Invalid(USAGE.to_owned()))
            } else {
                Err(CliCommandError::Failed(
                    "reword commit mode only accepts HEAD".to_owned(),
                ))
            }
        }
        [changelist_flag, name, description_flag, description]
            if changelist_flag == "-c" && description_flag == "-d" =>
        {
            let context = workspace_context(repo_root)?;
            let timestamp = timestamp_now()?;
            match context
                .store
                .reword_changelist(name, description, &timestamp)
            {
                Ok(()) => Ok(json!([{ "cl": name, "description": description }])),
                Err(WorkspaceStoreError::Workspace(WorkspaceOpError::MissingChangelist(_))) => {
                    Err(CliCommandError::Failed(format!("Change {name} unknown.")))
                }
                Err(error) => Err(CliCommandError::Failed(error.to_string())),
            }
        }
        _ => Err(CliCommandError::Invalid(USAGE.to_owned())),
    }
}

pub(super) fn run_move(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, CliCommandError> {
    run_move_with_pending_applier(
        args,
        repo_root,
        journal_event_id,
        crate::move_ops::apply_pending_moves,
    )
}

pub(super) fn run_move_with_pending_applier<F>(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
    apply_pending: F,
) -> Result<Value, CliCommandError>
where
    F: FnOnce(
        &WorkspaceContext,
        &crate::move_ops::MovePlan,
        &crate::move_ops::MoveOptions,
        &str,
    ) -> Result<crate::sidecar::PendingState, crate::move_ops::MoveError>,
{
    let parsed = crate::move_ops::parse_args(args).map_err(|error| match error {
        crate::move_ops::MoveError::Invalid(message) => CliCommandError::Invalid(message),
        crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
    })?;
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    reconcile_auto_discovered_files_with_lock(&context, &timestamp)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let before_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan =
        crate::move_ops::plan_moves(&context, &before_state, &parsed).map_err(
            |error| match error {
                crate::move_ops::MoveError::Invalid(message) => CliCommandError::Invalid(message),
                crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
            },
        )?;
    if parsed.dry_run {
        return Ok(crate::move_ops::render_output(&plan, true, None));
    }

    let snapshot_paths = crate::move_ops::snapshot_paths(&plan);

    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let before = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::Before,
        &timestamp,
        &before_state,
        &snapshot_paths,
    )?;

    let disk_tx = match crate::move_ops::execute_disk_moves(&context.repo_root, &plan) {
        Ok(tx) => tx,
        Err(failure) => {
            if failure.rollback_errors.is_empty() {
                let _ = cleanup_history_snapshot(Path::new(&before.file));
                return Err(match failure.error {
                    crate::move_ops::MoveError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
                });
            }
            // Rollback was incomplete: preserve the before-snapshot on disk so recovery
            // remains possible and surface its path in the error message.
            return Err(CliCommandError::Failed(format!(
                "{}; disk rollback failed ({}); recovery snapshot preserved at '{}'",
                failure.error,
                failure.rollback_errors.join("; "),
                before.file
            )));
        }
    };

    if let Err(error) = apply_pending(&context, &plan, &parsed, &timestamp) {
        match disk_tx.rollback() {
            Ok(()) => {
                let _ = cleanup_history_snapshot(Path::new(&before.file));
                return Err(match error {
                    crate::move_ops::MoveError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
                });
            }
            Err(rollback_errors) => {
                return Err(CliCommandError::Failed(format!(
                    "{error}; disk rollback failed ({}); recovery snapshot preserved at '{}'",
                    rollback_errors.join("; "),
                    before.file
                )));
            }
        }
    }

    disk_tx.commit();

    let after_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let after = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::After,
        &timestamp,
        &after_state,
        &snapshot_paths,
    )?;
    let retention = read_undo_retention(context.store.workspace_root())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    record_successful_mutation_with_retention(
        context.store.undo_history_path(),
        context.store.undo_lock_path(),
        context.store.undo_snapshot_root(),
        UndoOperation {
            extra: BTreeMap::new(),
            event_id: event_id.clone(),
            command: "move".to_owned(),
            argv: args.to_vec(),
            worktree: context.worktree.clone(),
            status: UndoStatus::Ok,
            recorded_at: timestamp.clone(),
            before,
            after,
            worktree_extra: Some(json!(snapshot_paths)),
            stash: None,
        },
        &timestamp,
        retention,
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(crate::move_ops::render_output(
        &plan,
        false,
        Some(&event_id),
    ))
}

pub(super) fn run_remove(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, CliCommandError> {
    let parsed = crate::remove_ops::parse_args(args).map_err(|error| match error {
        crate::remove_ops::RemoveError::Invalid(message) => CliCommandError::Invalid(message),
        crate::remove_ops::RemoveError::Failed(message) => CliCommandError::Failed(message),
    })?;
    if parsed.dry_run {
        let context = crate::workspace_init::readonly_workspace(repo_root)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        let pending_path =
            crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root())
                .pending_path(&context.worktree);
        let (pending, _) = crate::sidecar::read_pending(
            &pending_path,
            crate::workspace::default_pending_state("1970-01-01T00:00:00.000Z"),
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        let plan = crate::remove_ops::plan_remove(&context, &pending, repo_root, &parsed).map_err(
            |error| match error {
                crate::remove_ops::RemoveError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::remove_ops::RemoveError::Failed(message) => CliCommandError::Failed(message),
            },
        )?;
        return Ok(crate::remove_ops::render_output(&plan, true, None));
    }

    let timestamp = timestamp_now()?;
    crate::workspace_init::transaction_barrier(repo_root, timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let context = workspace_context(repo_root)?;
    let pre_scope_pathspecs = crate::remove_ops::scope_pathspecs_for_operands(
        &context.repository,
        repo_root,
        &parsed.operands,
    );
    reconcile_auto_discovered_files_scoped_with_lock(
        &context,
        &timestamp,
        pre_scope_pathspecs.as_deref(),
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let before_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan = crate::remove_ops::plan_remove(&context, &before_state, repo_root, &parsed)
        .map_err(|error| match error {
            crate::remove_ops::RemoveError::Invalid(message) => CliCommandError::Invalid(message),
            crate::remove_ops::RemoveError::Failed(message) => CliCommandError::Failed(message),
        })?;

    let snapshot_paths = crate::remove_ops::snapshot_paths(&plan);
    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let before = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::Before,
        &timestamp,
        &before_state,
        &snapshot_paths,
    )?;

    let backups = match crate::remove_ops::execute_plain_disk_deletes(&context.repo_root, &plan) {
        Ok(backups) => backups,
        Err(error) => {
            cleanup_history_snapshot(Path::new(&before.file)).map_err(CliCommandError::Failed)?;
            return Err(match error {
                crate::remove_ops::RemoveError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::remove_ops::RemoveError::Failed(message) => CliCommandError::Failed(message),
            });
        }
    };

    if let Err(error) = crate::remove_ops::apply_pending_removes(&context, &plan, &timestamp) {
        let _ = crate::remove_ops::restore_disk_backups(&backups);
        cleanup_history_snapshot(Path::new(&before.file)).map_err(CliCommandError::Failed)?;
        return Err(match error {
            crate::remove_ops::RemoveError::Invalid(message) => CliCommandError::Invalid(message),
            crate::remove_ops::RemoveError::Failed(message) => CliCommandError::Failed(message),
        });
    }

    let after_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let after = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::After,
        &timestamp,
        &after_state,
        &snapshot_paths,
    )?;
    let retention = read_undo_retention(context.store.workspace_root())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    record_successful_mutation_with_retention(
        context.store.undo_history_path(),
        context.store.undo_lock_path(),
        context.store.undo_snapshot_root(),
        UndoOperation {
            extra: BTreeMap::new(),
            event_id: event_id.clone(),
            command: "remove".to_owned(),
            argv: args.to_vec(),
            worktree: context.worktree.clone(),
            status: UndoStatus::Ok,
            recorded_at: timestamp.clone(),
            before,
            after,
            worktree_extra: Some(json!(snapshot_paths)),
            stash: None,
        },
        &timestamp,
        retention,
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(crate::remove_ops::render_output(
        &plan,
        false,
        Some(&event_id),
    ))
}

pub(super) fn run_revert(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, CliCommandError> {
    reject_native_typed_ownership_before_context(repo_root, true)?;
    let mut all = false;
    let mut force = false;
    let mut changelist = None;
    let mut raw_paths = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-a" => all = true,
            "-c" => {
                index += 1;
                let Some(name) = args.get(index) else {
                    return Err(CliCommandError::Invalid(
                        "usage: revert [-f] [-a] [-c <changelist>] <path-or-change>...".to_owned(),
                    ));
                };
                changelist = Some(name.as_str());
            }
            "-f" => force = true,
            "--" => {
                raw_paths.extend(args[index + 1..].iter().map(String::as_str));
                break;
            }
            argument if argument.starts_with('-') => {
                return Err(CliCommandError::Invalid(
                    "usage: revert [-f] [-a] [-c <changelist>] <path-or-change>...".to_owned(),
                ));
            }
            path => raw_paths.push(path),
        }
        index += 1;
    }
    if all && !raw_paths.is_empty() {
        return Err(CliCommandError::Invalid(
            "-a and file arguments are mutually exclusive".to_owned(),
        ));
    }
    if !all && raw_paths.is_empty() {
        return Err(CliCommandError::Invalid(
            "revert requires -a or at least one file path".to_owned(),
        ));
    }
    if force && (all || changelist.is_some() || raw_paths.len() != 1) {
        return Err(CliCommandError::Invalid(
            "-f is only valid when reverting one submitted change".to_owned(),
        ));
    }

    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let guard_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reject_native_typed_ownership(&guard_state, true)?;
    if !all
        && changelist.is_none()
        && raw_paths.len() == 1
        && crate::path_policy::classify_selector(raw_paths[0]).is_none()
    {
        let raw_candidate = raw_paths[0];
        let mut state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        let candidate_path = crate::path_policy::repo_relative_literal_for_root(
            raw_candidate,
            &context.repo_root,
            repo_root,
        )
        .ok()
        .filter(|path| !path.is_empty());
        let mut opened = candidate_path
            .as_deref()
            .is_some_and(|path| find_opened_file(&state, path).is_some());
        if state.changelists.contains_key(raw_candidate) {
            return Err(CliCommandError::Failed(format!(
                "cannot revert pending changelist '{raw_candidate}' as a submitted change"
            )));
        }
        if !opened
            && candidate_path
                .as_deref()
                .is_some_and(|path| fs::metadata(context.repo_root.join(path)).is_ok())
        {
            reconcile_auto_discovered_files_with_lock(&context, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            state = context
                .store
                .read(timestamp.clone())
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            opened = candidate_path
                .as_deref()
                .is_some_and(|path| find_opened_file(&state, path).is_some());
        }
        if !opened {
            match context.repository.resolve_commitish(raw_candidate) {
                Ok(commit) => {
                    let metadata = read_repo_meta(&context.repo_root)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(
                                "repository metadata is missing; initialize the workspace first"
                                    .to_owned(),
                            )
                        })?;
                    let result = context
                        .store
                        .revert_submitted_change(
                            &context.repo_root,
                            &context.repository,
                            &metadata.clone_prefix,
                            commit,
                            force,
                            &timestamp,
                        )
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    return Ok(json!([{
                        "cl": result.changelist,
                        "revertOf": result.target,
                        "paths": result.paths,
                    }]));
                }
                Err(error) if looks_like_revision(raw_candidate) => {
                    return Err(CliCommandError::Failed(error.to_string()));
                }
                Err(_) if force => {
                    return Err(CliCommandError::Invalid(
                        "-f is only valid when reverting one submitted change".to_owned(),
                    ));
                }
                Err(_) => {}
            }
        }
    }
    let pre_scope_pathspecs = if !all && !raw_paths.is_empty() {
        let pre_state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        let pending_dir_exists = |relative_dir: &str| {
            let prefix = format!("{}/", normalize_workspace_path(relative_dir));
            pre_state.changelists.values().any(|change| {
                change.files.iter().any(|file| {
                    state_relative_path(&context.repo_root, &file.workspace_path)
                        .starts_with(&prefix)
                })
            })
        };
        let mut pre_selectors = Vec::with_capacity(raw_paths.len());
        let mut all_resolved = true;
        for raw_path in &raw_paths {
            match crate::path_policy::resolve_opened_selector(
                raw_path,
                &context.repo_root,
                repo_root,
                pending_dir_exists,
            ) {
                Ok(selector) => pre_selectors.push(selector),
                Err(_) => {
                    all_resolved = false;
                    break;
                }
            }
        }
        if all_resolved {
            crate::path_policy::scope_pathspecs_for_selectors(&pre_selectors)
        } else {
            None
        }
    } else {
        None
    };
    reconcile_auto_discovered_files_scoped_with_lock(
        &context,
        &timestamp,
        pre_scope_pathspecs.as_deref(),
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let before_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reject_native_typed_ownership(&before_state, true)?;
    let opened_dir_exists = |relative_dir: &str| {
        let prefix = format!("{}/", normalize_workspace_path(relative_dir));
        before_state.changelists.values().any(|change| {
            change.files.iter().any(|file| {
                state_relative_path(&context.repo_root, &file.workspace_path).starts_with(&prefix)
            })
        })
    };
    let mut paths = Vec::with_capacity(raw_paths.len());
    for raw_path in raw_paths {
        let selector = crate::path_policy::resolve_opened_selector(
            raw_path,
            &context.repo_root,
            repo_root,
            opened_dir_exists,
        )
        .map_err(|error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                CliCommandError::Failed(message)
            }
        })?;
        match selector {
            crate::path_policy::OpenedSelector::Literal(path)
            | crate::path_policy::OpenedSelector::Pattern(path) => {
                paths.push(normalize_workspace_path(&path));
            }
        }
    }
    let planned_targets =
        crate::workspace_ops::select_revert_targets(&before_state, &paths, changelist, all)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut target_paths = Vec::with_capacity(planned_targets.len() * 2);
    for target in &planned_targets {
        if target.file.action == crate::remove_ops::UNTRACK_ACTION {
            continue;
        }
        target_paths.push(git_relative_path(
            &context.repo_root,
            &target.file.workspace_path,
        ));
        if let Some(moved_from) = target.file.moved_from.as_deref() {
            target_paths.push(git_relative_path(&context.repo_root, moved_from));
        }
    }
    target_paths.sort();
    target_paths.dedup();
    let before = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::Before,
        &timestamp,
        &before_state,
        &target_paths,
    )?;
    let targets = match context.store.revert_opened_files_with_repository(
        &context.repo_root,
        &paths,
        changelist,
        all,
        &timestamp,
        &context.repository,
    ) {
        Ok(targets) => targets,
        Err(error) => {
            cleanup_history_snapshot(Path::new(&before.file)).map_err(CliCommandError::Failed)?;
            return Err(CliCommandError::Failed(error.to_string()));
        }
    };
    let after_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let after = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::After,
        &timestamp,
        &after_state,
        &target_paths,
    )?;
    if targets.is_empty() {
        cleanup_history_snapshot(Path::new(&before.file)).map_err(CliCommandError::Failed)?;
        cleanup_history_snapshot(Path::new(&after.file)).map_err(CliCommandError::Failed)?;
    } else {
        let retention = read_undo_retention(context.store.workspace_root())
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        record_successful_mutation_with_retention(
            context.store.undo_history_path(),
            context.store.undo_lock_path(),
            context.store.undo_snapshot_root(),
            UndoOperation {
                extra: BTreeMap::new(),
                event_id,
                command: "revert".to_owned(),
                argv: args.to_vec(),
                worktree: context.worktree.clone(),
                status: UndoStatus::Ok,
                recorded_at: timestamp.clone(),
                before,
                after,
                worktree_extra: Some(json!(target_paths)),
                stash: None,
            },
            &timestamp,
            retention,
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    let records = targets
        .into_iter()
        .map(|target| {
            let is_untrack = target.target.file.action == crate::remove_ops::UNTRACK_ACTION;
            let mut record = serde_json::Map::new();
            record.insert(
                "path".to_owned(),
                json!(if is_untrack {
                    normalize_workspace_path_preserving_case(&git_relative_path(
                        repo_root,
                        &target.target.file.workspace_path,
                    ))
                } else {
                    state_relative_path(repo_root, &target.target.file.workspace_path)
                }),
            );
            record.insert("action".to_owned(), json!("reverted"));
            record.insert("cl".to_owned(), json!(target.target.changelist));
            record.insert(
                "was".to_owned(),
                json!(if is_untrack {
                    "delete"
                } else {
                    target.target.file.action.as_str()
                }),
            );
            if is_untrack {
                record.insert("keepLocal".to_owned(), json!(true));
            }
            Value::Object(record)
        })
        .collect::<Vec<_>>();
    Ok(json!(records))
}

pub(crate) fn revert_file_chunk_journaled(
    repo_root: &Path,
    rel: &str,
    expected_new: &str,
    patched: &str,
) -> Result<(), String> {
    let argv = vec!["revert".to_owned(), rel.to_owned()];
    let mut diagnostics = Vec::new();
    let mut journal = RuntimeJournalCapture::start_with_repository(
        repo_root,
        None,
        &argv,
        Instant::now(),
        &mut diagnostics,
    );
    let event_id = journal
        .as_ref()
        .map(|session| session.event_id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let outcome: Result<(), String> = (|| {
        let context = workspace_context(repo_root).map_err(|error| error.message())?;
        let timestamp = timestamp_now().map_err(|error| error.message())?;
        reconcile_auto_discovered_files_with_lock(&context, &timestamp)
            .map_err(|error| error.to_string())?;
        let before_state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| error.to_string())?;
        reject_native_typed_ownership(&before_state, true).map_err(|error| error.message())?;

        let full_path = context.repo_root.join(rel);
        let target_paths = vec![git_relative_path(&context.repo_root, rel)];

        let lock =
            crate::locks::LockGuard::acquire(context.store.lock_path()).map_err(|error| {
                format!("soda: cannot acquire workspace lock for chunk revert: {error}")
            })?;
        let live_text = match fs::read(&full_path) {
            Ok(bytes) => String::from_utf8(bytes)
                .map_err(|_| format!("soda: cannot revert chunk in non-UTF-8 file {rel}."))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("soda: failed reading {rel}: {error}")),
        };
        if live_text != expected_new {
            return Err(
                "soda: file changed on disk before chunk revert. Refresh and retry.".to_owned(),
            );
        }

        let before = capture_revert_snapshot(
            &context,
            &event_id,
            SnapshotLabel::Before,
            &timestamp,
            &before_state,
            &target_paths,
        )
        .map_err(|error| error.message())?;

        if let Err(error) = crate::sidecar::write_bytes_atomic(&full_path, patched.as_bytes()) {
            let _ = cleanup_history_snapshot(Path::new(&before.file));
            return Err(format!(
                "soda: failed writing chunk revert to {rel}: {error}"
            ));
        }
        drop(lock);

        let after_state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| error.to_string())?;
        let after = capture_revert_snapshot(
            &context,
            &event_id,
            SnapshotLabel::After,
            &timestamp,
            &after_state,
            &target_paths,
        )
        .map_err(|error| error.message())?;
        let retention = read_undo_retention(context.store.workspace_root())
            .map_err(|error| error.to_string())?;
        record_successful_mutation_with_retention(
            context.store.undo_history_path(),
            context.store.undo_lock_path(),
            context.store.undo_snapshot_root(),
            UndoOperation {
                extra: BTreeMap::new(),
                event_id: event_id.clone(),
                command: "revert".to_owned(),
                argv: argv.clone(),
                worktree: context.worktree.clone(),
                status: UndoStatus::Ok,
                recorded_at: timestamp.clone(),
                before,
                after,
                worktree_extra: Some(json!(target_paths)),
                stash: None,
            },
            &timestamp,
            retention,
        )
        .map_err(|error| error.to_string())?;
        Ok(())
    })();

    if let Some(session) = journal.as_mut() {
        if outcome.is_ok() {
            session.undo.eligible = Some(true);
            session.undo.reason = None;
        }
    }
    if let Some(session) = journal {
        let output = match &outcome {
            Ok(()) => CliOutput {
                exit_code: SUCCESS_EXIT_CODE,
                stdout: json!({
                    "ok": true,
                    "data": [{ "path": rel, "action": "reverted" }]
                })
                .to_string(),
                stderr: String::new(),
            },
            Err(error) => CliOutput {
                exit_code: COMMAND_ERROR_EXIT_CODE,
                stdout: json!({
                    "ok": false,
                    "error": error
                })
                .to_string(),
                stderr: String::new(),
            },
        };
        let _ = session.finish(&output, &[]);
    }
    outcome
}

pub(super) fn parse_history_move_args(
    args: &[String],
    direction: HistoryDirection,
) -> Result<(String, bool), CliCommandError> {
    let command = match direction {
        HistoryDirection::Undo => "undo",
        HistoryDirection::Redo => "redo",
    };
    let usage = format!("usage: {command} <eventId> [-n]");
    let mut event_id = None;
    let mut dry_run = false;
    for argument in args {
        match argument.as_str() {
            "-n" if !dry_run => dry_run = true,
            "-n" => return Err(CliCommandError::Invalid(usage)),
            argument if argument.starts_with('-') => {
                return Err(CliCommandError::Invalid(usage));
            }
            argument if event_id.is_none() => event_id = Some(argument.to_owned()),
            _ => return Err(CliCommandError::Invalid(usage)),
        }
    }
    event_id
        .filter(|event_id| !event_id.is_empty())
        .map(|event_id| (event_id, dry_run))
        .ok_or(CliCommandError::Invalid(usage))
}

pub(super) fn capture_history_snapshot(
    context: &WorkspaceContext,
    pending: &PendingState,
    snapshot_dir: &Path,
    recorded_at: &str,
    worktree_paths: Option<&[String]>,
    reuse: &crate::snapshot::CaptureReuse<'_>,
) -> Result<UndoSnapshotRef, String> {
    // The after state of a submit must name the commit that the submit created.
    let (head, ref_name) = context
        .repository
        .current_head()
        .map_err(|error| error.to_string())?;
    let sidequests_json = match context
        .profile_dir
        .as_ref()
        .map_err(|error| error.to_string())?
    {
        Some(profile_dir) => {
            let sidequests_path = profile_dir.join("sidequests.json");
            read_scoped_sidequests(&sidequests_path, &context.repo_root)
                .map_err(|error| error.to_string())?
        }
        None => Vec::new(),
    };
    let input = SnapshotCaptureInput {
        workspace_root: &context.store.workspace_root(),
        repo_root: &context.repo_root,
        worktree: &context.worktree,
        head: head.as_deref(),
        ref_name: ref_name.as_deref(),
        created_at: recorded_at,
        pending,
        sidequests_json: &sidequests_json,
        state_info: None,
    };
    let manifest =
        crate::snapshot::capture_snapshot_reusing(snapshot_dir, &input, worktree_paths, reuse)
            .map_err(|error| error.to_string())?;
    let rel = snapshot_dir
        .file_name()
        .ok_or_else(|| {
            format!(
                "undo snapshot path has no event component: {}",
                snapshot_dir.display()
            )
        })?
        .to_string_lossy()
        .into_owned();
    Ok(UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel,
        state_hash: manifest.state_hash,
    })
}

pub(super) fn cleanup_history_snapshot(snapshot_dir: &Path) -> Result<(), String> {
    let removed = if snapshot_dir.is_file() {
        fs::remove_file(snapshot_dir)
    } else {
        fs::remove_dir_all(snapshot_dir)
    };
    match removed {
        Ok(()) => crate::undo::unpin_images(
            snapshot_dir.parent().unwrap_or(snapshot_dir),
            &[snapshot_dir.to_path_buf()],
        )
        .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "could not remove temporary undo snapshot {}: {error}",
            snapshot_dir.display()
        )),
    }
}

pub(super) fn history_move_output(
    direction: HistoryDirection,
    operation: &UndoOperation,
    dry_run: bool,
    would_stash_workspace_changes: bool,
    restored_workspace_changes: Option<String>,
) -> Value {
    let common = json!({
        "eventId": operation.event_id,
        "command": operation.command,
        "status": operation.status,
        "worktree": operation.worktree,
        "dryRun": dry_run,
        "wouldStashWorkspaceChanges": would_stash_workspace_changes,
    });
    match direction {
        HistoryDirection::Undo => {
            let mut output = common;
            output["stashedWorkspaceChanges"] = operation
                .stash
                .as_ref()
                .map(|_| Value::String("snapshot".to_owned()))
                .unwrap_or(Value::Null);
            output["redoneBy"] = Value::String("sd redo".to_owned());
            output
        }
        HistoryDirection::Redo => {
            let mut output = common;
            output["restoredWorkspaceChanges"] = restored_workspace_changes
                .map(|_| Value::String("snapshot".to_owned()))
                .unwrap_or(Value::Null);
            output["undoneBy"] = Value::String("sd undo".to_owned());
            output
        }
    }
}

pub(super) fn preserves_unscoped_revert_worktree(operation: &UndoOperation) -> bool {
    if !matches!(operation.command.as_str(), "revert" | "move" | "remove") {
        return false;
    }
    let Ok(before) = read_snapshot_manifest(&operation.before.file) else {
        return false;
    };
    let Ok(after) = read_snapshot_manifest(&operation.after.file) else {
        return false;
    };
    let before_paths = before
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .chain(before.deleted_worktree_files)
        .collect::<BTreeSet<_>>();
    let after_paths = after
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .chain(after.deleted_worktree_files)
        .collect::<BTreeSet<_>>();
    if before_paths != after_paths {
        return false;
    }
    if before_paths.is_empty() {
        return operation.worktree_extra == Some(json!([]));
    }
    true
}

pub(super) fn run_history_move(
    args: &[String],
    repo_root: &Path,
    direction: HistoryDirection,
) -> Result<Value, CliCommandError> {
    let (event_id, dry_run) = parse_history_move_args(args, direction)?;
    let (context, unfinished) =
        crate::workspace_init::cli_workspace_for_history_move(repo_root, timestamp_now()?)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    if let Some(record) = &unfinished {
        let same = record.direction == direction && record.operation.event_id == event_id;
        // Another worktree of this repository has the files that are in a mixed state.
        if !same || dry_run || record.operation.worktree != context.worktree {
            return Err(CliCommandError::Failed(format!(
                "{} in worktree {}",
                record.refusal(),
                record.operation.worktree
            )));
        }
    }
    let history_path = context.store.undo_history_path();
    let history =
        read_history(&history_path).map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan = prepare_history_restore(&history, direction, &event_id)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let source_snapshot = match direction {
        HistoryDirection::Undo => &plan.operation.after,
        HistoryDirection::Redo => &plan.operation.before,
    };
    let manifest = read_snapshot_manifest(Path::new(&source_snapshot.file))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    assert_snapshot_ownership_supported(Path::new(&source_snapshot.file), &manifest)
        .map_err(CliCommandError::Failed)?;
    let timestamp = timestamp_now()?;
    let mut pending = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let expected_state_hash = match direction {
        HistoryDirection::Undo => &plan.operation.after.state_hash,
        HistoryDirection::Redo => &plan.operation.before.state_hash,
    };
    let source_snapshot = match direction {
        HistoryDirection::Undo => &plan.operation.after,
        HistoryDirection::Redo => &plan.operation.before,
    };
    let source_manifest = read_snapshot_manifest(Path::new(&source_snapshot.file))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let source_worktree_paths = source_manifest
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut source_worktree_paths = source_worktree_paths;
    source_worktree_paths.extend(source_manifest.deleted_worktree_files.iter().cloned());
    source_worktree_paths.sort();
    source_worktree_paths.dedup();
    let preserve_unscoped_worktree = preserves_unscoped_revert_worktree(&plan.operation);
    // Set aside every file that the repeated restore can replace.
    let mut captured_paths = source_worktree_paths.clone();
    if let Some(record) = &unfinished {
        captured_paths.extend(record.kept.iter().filter_map(|file| {
            let path = file.path.strip_prefix(&context.repo_root).ok()?;
            Some(path.to_string_lossy().replace('\\', "/"))
        }));
        captured_paths.sort();
        captured_paths.dedup();
    }
    let current_snapshot_dir = if dry_run {
        std::env::temp_dir().join(format!("soda-rs-history-preview-{}", Uuid::new_v4()))
    } else {
        validate_event_id(&event_id).map_err(|error| CliCommandError::Failed(error.to_string()))?;
        context
            .store
            .undo_snapshot_root()
            .join(format!("{event_id}-current-{}", Uuid::new_v4()))
    };
    let current_snapshot_path = current_snapshot_dir.clone();
    let current_snapshot = match capture_history_snapshot(
        &context,
        &pending,
        &current_snapshot_dir,
        &timestamp,
        preserve_unscoped_worktree.then_some(captured_paths.as_slice()),
        &crate::snapshot::CaptureReuse {
            also: &captured_paths,
            ..Default::default()
        },
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let cleanup = cleanup_history_snapshot(&current_snapshot_dir);
            return Err(CliCommandError::Failed(match cleanup {
                Ok(()) => error,
                Err(cleanup_error) => format!("{error}; {cleanup_error}"),
            }));
        }
    };
    let current_state_hash = current_snapshot.state_hash.clone();
    let drifted = current_state_hash != *expected_state_hash;

    if dry_run {
        cleanup_history_snapshot(&current_snapshot_dir).map_err(CliCommandError::Failed)?;
        return Ok(history_move_output(
            direction,
            &plan.operation,
            true,
            drifted,
            None,
        ));
    }

    let resumed = unfinished.is_some();
    if !drifted && !resumed {
        cleanup_history_snapshot(&current_snapshot_path).map_err(CliCommandError::Failed)?;
    }
    let started = match unfinished {
        Some(record) => {
            pending = record.pending.clone();
            let set_aside = UndoStashEntry {
                event_id: format!("{event_id}-interrupted-{}", Uuid::new_v4()),
                command: plan.operation.command.clone(),
                recorded_at: plan.operation.recorded_at.clone(),
                discarded_at: timestamp.clone(),
                stash: current_snapshot,
            };
            resume_history_restore(
                &history_path,
                context.store.undo_lock_path(),
                record,
                set_aside,
            )
        }
        None => begin_history_restore_with_drift(
            &history_path,
            context.store.undo_lock_path(),
            direction,
            &event_id,
            &current_state_hash,
            drifted.then_some(current_snapshot),
        ),
    };
    let transaction = match started {
        Ok(transaction) => transaction,
        Err(error) => {
            let error = error.to_string();
            if let Err(cleanup_error) = cleanup_history_snapshot(&current_snapshot_path) {
                return Err(CliCommandError::Failed(format!("{error}; {cleanup_error}")));
            }
            return Err(CliCommandError::Failed(error));
        }
    };
    let restored_workspace_changes = if direction == HistoryDirection::Redo {
        plan.operation.stash.as_ref().map(|stash| stash.rel.clone())
    } else {
        None
    };
    let mut target_worktree_paths = transaction
        .plan()
        .manifest
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    // INVARIANT: A file that the target commit holds is part of the target state, even when the saved
    // state lists only changed files. Without this, redo of a submitted add deletes the file.
    target_worktree_paths.extend(
        context
            .repository
            .paths_in_commit(
                transaction.plan().manifest.head.as_deref(),
                &source_worktree_paths,
            )
            .map_err(|error| CliCommandError::Failed(error.to_string()))?,
    );
    let pending_for_restore = prepare_pending_for_history_restore(
        &pending,
        &context.repo_root,
        &source_worktree_paths,
        &target_worktree_paths,
    );
    let snapshot_dir = transaction.plan().snapshot_dir.clone();
    let workspace_root = context.store.workspace_root();
    let sidequests_path = context
        .profile_dir
        .as_ref()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let sidequests_path = sidequests_path
        .as_ref()
        .map(|profile_dir| profile_dir.join("sidequests.json"));
    let input = SnapshotRestoreInput {
        snapshot_dir: &snapshot_dir,
        workspace_root: &workspace_root,
        repo_root: &context.repo_root,
        pending: &pending_for_restore,
        sidequests_path: sidequests_path.as_deref(),
    };

    let (_, operation) =
        restore_history_transaction_with_options(transaction, &input, preserve_unscoped_worktree)
            .map_err(|error| {
            CliCommandError::Failed(match read_restore_record(&history_path) {
                Ok(Some(record)) => format!("{error}. {}", record.refusal()),
                _ => error.to_string(),
            })
        })?;
    Ok(history_move_output(
        direction,
        &operation,
        false,
        false,
        restored_workspace_changes,
    ))
}

pub(super) fn capture_revert_snapshot(
    context: &WorkspaceContext,
    event_id: &str,
    label: SnapshotLabel,
    recorded_at: &str,
    pending: &PendingState,
    worktree_paths: &[String],
) -> Result<UndoSnapshotRef, CliCommandError> {
    let snapshot_dir = snapshot_path(context.store.workspace_root(), event_id, label)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let workspace_root = context.store.workspace_root();
    let repository_info = context.repository.info();
    let sidequests_json = match context
        .profile_dir
        .as_ref()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
    {
        Some(profile_dir) => {
            let sidequests_path = profile_dir.join("sidequests.json");
            read_scoped_sidequests(&sidequests_path, &context.repo_root)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
        }
        None => Vec::new(),
    };
    // The before image has the same lifetime, so the after image stores only the difference.
    let base = match label {
        SnapshotLabel::After => Some(
            snapshot_path(
                context.store.workspace_root(),
                event_id,
                SnapshotLabel::Before,
            )
            .map_err(|error| CliCommandError::Failed(error.to_string()))?,
        )
        .filter(|path| path.is_file()),
        SnapshotLabel::Before | SnapshotLabel::Current => None,
    };
    let manifest = crate::snapshot::capture_snapshot_reusing(
        &snapshot_dir,
        &SnapshotCaptureInput {
            workspace_root: &workspace_root,
            repo_root: &context.repo_root,
            worktree: &context.worktree,
            head: repository_info.head.as_deref(),
            ref_name: repository_info.head_name.as_deref(),
            created_at: recorded_at,
            pending,
            sidequests_json: &sidequests_json,
            state_info: None,
        },
        Some(worktree_paths),
        &crate::snapshot::CaptureReuse {
            files: None,
            base: base.as_deref(),
            also: &[],
        },
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let rel = snapshot_dir
        .file_name()
        .ok_or_else(|| {
            CliCommandError::Failed(format!(
                "undo snapshot path has no event component: {}",
                snapshot_dir.display()
            ))
        })?
        .to_string_lossy()
        .into_owned();
    Ok(UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel,
        state_hash: manifest.state_hash,
    })
}

pub(super) fn looks_like_revision(candidate: &str) -> bool {
    let trimmed = candidate.trim();
    trimmed.eq_ignore_ascii_case("HEAD")
        || trimmed.eq_ignore_ascii_case("FETCH_HEAD")
        || trimmed.eq_ignore_ascii_case("ORIG_HEAD")
        || trimmed.eq_ignore_ascii_case("MERGE_HEAD")
        || trimmed.starts_with("refs/")
        || trimmed.contains('^')
        || trimmed.contains('~')
        || trimmed.contains(':')
        || trimmed.contains('@')
        || (trimmed.len() >= 4
            && trimmed.len() <= 64
            && trimmed
                .chars()
                .all(|character| character.is_ascii_hexdigit()))
}

pub(super) fn run_reference_transaction_phase(
    repository: &crate::git_engine::GitRepository,
    repo_root: &Path,
    phase: &str,
    old_oid: &str,
    new_oid: &str,
    reference: &str,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(), String> {
    let result = crate::hook_protocol::run_guard_hook_result_with_repository(
        repository,
        repo_root,
        "reference-transaction",
        [phase.to_owned()],
        format!("{old_oid} {new_oid} {reference}\n").into_bytes(),
    );
    let Some(result) = result else {
        return Ok(());
    };
    hook_journal.push(result.journal_entry());
    if result.guard_succeeded() {
        Ok(())
    } else {
        Err(format!(
            "reference-transaction {phase} phase failed: {}",
            crate::hook_protocol::format_hook_failure(&result)
        ))
    }
}

pub(super) fn reference_transaction_failure_with_abort(
    repository: &crate::git_engine::GitRepository,
    repo_root: &Path,
    old_oid: &str,
    new_oid: &str,
    reference: &str,
    error: String,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> String {
    match run_reference_transaction_phase(
        repository,
        repo_root,
        "aborted",
        old_oid,
        new_oid,
        reference,
        hook_journal,
    ) {
        Ok(()) => error,
        Err(aborted_error) => format!("{error}; {aborted_error}"),
    }
}
