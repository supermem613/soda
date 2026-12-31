use super::*;
mod approval;

pub(super) fn run_submit(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, CliCommandError> {
    let mut phases = crate::perf::Steps::start("submit:context");
    reject_native_typed_ownership_before_context(repo_root, true)?;
    let invocation_cwd = repo_root;
    let mut changelist = DEFAULT_CHANGELIST;
    let mut description = None;
    let mut path_list_source = None;
    let mut nul_delimited = false;
    let mut default_only = false;
    let mut ignore_unopened = false;
    let mut push = false;
    let mut preview = false;
    let mut approval_token = None;
    let mut expected_tip = None;
    let mut expected_source = None;
    let mut expected_binding = None;
    let mut expected_endpoint = None;
    let mut file_arguments = Vec::new();
    let usage = || {
        CliCommandError::Invalid(
            "usage: submit [-c <cl>] [-d <text>] [-T <file|->] [-0] [-x] [-i] [-p] [-n|-A <token>] [-s <oid|none>] [-e <oid|none>] [-b <branch>] [-E <id>] [files...]"
                .to_owned(),
        )
    };
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-c" => changelist = arguments.next().ok_or_else(usage)?.as_str(),
            "-d" => description = Some(arguments.next().ok_or_else(usage)?.as_str()),
            "-T" => path_list_source = Some(arguments.next().ok_or_else(usage)?.as_str()),
            "-p" => push = true,
            "-n" => preview = true,
            "-A" => approval_token = Some(arguments.next().ok_or_else(usage)?.as_str()),
            "-s" => {
                let value = arguments.next().ok_or_else(usage)?;
                expected_source = Some(if value == "none" {
                    None
                } else {
                    Some(
                        crate::workflows::remote_sync::parse_expected_source(value)
                            .map_err(CliCommandError::Invalid)?,
                    )
                });
            }
            "-e" => expected_tip = Some(arguments.next().ok_or_else(usage)?.to_owned()),
            "-E" => {
                let value = arguments.next().ok_or_else(usage)?;
                expected_endpoint = Some(
                    crate::workflows::remote_sync::parse_expected_endpoint(value)
                        .map_err(CliCommandError::Invalid)?,
                );
            }
            "-b" => expected_binding = Some(arguments.next().ok_or_else(usage)?.to_owned()),
            "-0" => nul_delimited = true,
            "-x" => default_only = true,
            "-i" => ignore_unopened = true,
            "--" => {
                file_arguments.extend(arguments);
                break;
            }
            flag if flag.starts_with('-') => return Err(usage()),
            _ => file_arguments.push(argument),
        }
    }
    if nul_delimited && path_list_source.is_none() {
        return Err(CliCommandError::Invalid(
            "-0 requires -T <file|->".to_owned(),
        ));
    }
    let strict = preview || approval_token.is_some();
    if expected_source == Some(None) && (!strict || expected_tip.as_deref() != Some("none")) {
        return Err(CliCommandError::Invalid(
            "-s none requires -p -e none and -n or -A".to_owned(),
        ));
    }
    if strict
        && (!push
            || path_list_source.is_none()
            || !file_arguments.is_empty()
            || changelist != DEFAULT_CHANGELIST
            || (preview && approval_token.is_some()))
    {
        return Err(CliCommandError::Invalid("use submit -p -T <file|-> with either -n or -A <token> and no positional paths or named changelist".to_owned()));
    }
    if expected_source.is_some() && !push {
        return Err(CliCommandError::Invalid("-s requires -p".to_owned()));
    }
    if expected_tip.is_some() && !push {
        return Err(CliCommandError::Invalid("-e requires -p".to_owned()));
    }
    if expected_binding.is_some() && !push {
        return Err(CliCommandError::Invalid("-b requires -p".to_owned()));
    }
    if expected_endpoint.is_some() && !push {
        return Err(CliCommandError::Invalid("-E requires -p".to_owned()));
    }

    let context = if preview {
        crate::workspace_init::readonly_workspace(repo_root)
    } else {
        crate::workspace_init::cli_workspace_for_transaction_recovery(repo_root, timestamp_now()?)
    }
    .map_err(approval::failed)?;
    let repo_root = context.repo_root.as_path();
    let mut literal_paths = Vec::new();
    if let Some(source) = path_list_source {
        let raw_paths =
            crate::cli::path_list::read_path_list(source, nul_delimited, invocation_cwd).map_err(
                |error| match error {
                    crate::cli::path_list::PathListError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::cli::path_list::PathListError::Failed(message) => {
                        CliCommandError::Failed(message)
                    }
                },
            )?;
        literal_paths = crate::cli::path_list::resolve_literal_repo_paths(
            &raw_paths,
            repo_root,
            invocation_cwd,
        )
        .map_err(|error| match error {
            crate::cli::path_list::PathListError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::cli::path_list::PathListError::Failed(message) => {
                CliCommandError::Failed(message)
            }
        })?;
    }
    let timestamp = timestamp_now()?;
    if strict {
        if literal_paths.is_empty() {
            return Err(CliCommandError::Invalid(
                "approval requires a non-empty literal path list".to_owned(),
            ));
        }
        literal_paths.sort();
        literal_paths.dedup();
    }
    phases.next("submit:push-preflight");
    let prefetched_push = if push {
        match crate::workflows::remote_sync::validate_push_preconditions(
            &context,
            &timestamp,
            expected_binding.as_deref(),
            expected_tip.as_deref(),
            expected_source,
            expected_endpoint.as_deref(),
            strict,
        ) {
            Ok((destination, head, id)) => {
                if strict {
                    expected_source = Some(head);
                    expected_binding =
                        Some(format!("{}/{}", destination.remote, destination.branch));
                    expected_tip = Some(
                        destination
                            .tip
                            .map_or_else(|| "none".to_owned(), |oid| oid.to_string()),
                    );
                    expected_endpoint = Some(id.ok_or_else(|| {
                        approval::failed("publication requires a stable push endpoint ID")
                    })?);
                }
                Some(destination)
            }
            Err(error) => return Err(publication_error(error)),
        }
    } else {
        None
    };
    phases.next("submit:guard");
    let guard_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reject_native_typed_ownership(&guard_state, true)?;
    let merge_paths = WorkspacePaths::new(context.store.workspace_root());
    let unsubmit_path = context.store.unsubmit_transaction_path();
    if unsubmit_path.exists() {
        match crate::unsubmit::validate_restart_transaction(&context.repository, &unsubmit_path)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
        {
            crate::unsubmit::UnsubmitTransactionState::Active => {
                return Err(CliCommandError::Failed(
                    "an unsubmit transaction is in progress; resume it with 'sd unsubmit'"
                        .to_owned(),
                ));
            }
            crate::unsubmit::UnsubmitTransactionState::Complete
            | crate::unsubmit::UnsubmitTransactionState::Missing => {}
        }
    }
    if merge_paths
        .merge_transaction_path(&context.worktree)
        .exists()
    {
        if expected_source.is_some() || expected_endpoint.is_some() {
            return Err(CliCommandError::Failed(
                "guarded submit requires a single parent. Run 'sd merge continue' and review the merge before pushing.".to_owned(),
            ));
        }
        let mut value = crate::merge::continue_from_submit(&context).map_err(|error| {
            CliCommandError::Failed(format!("could not finalize merge during submit: {error}"))
        })?;
        if push {
            let mut push_args = Vec::new();
            if let Some(binding) = expected_binding {
                push_args.extend(["-b".to_owned(), binding]);
            }
            if let Some(tip) = expected_tip {
                push_args.extend(["-e".to_owned(), tip]);
            }
            push_receipt(
                &context,
                &mut value[0],
                &push_args,
                prefetched_push.as_ref(),
                hook_journal,
            )?;
            // A sync with another remote still needs its own push, so that note must stay.
            if value[0]["next"] == "sd push" {
                if let Some(receipt) = value[0].as_object_mut() {
                    receipt.remove("published");
                    receipt.remove("next");
                }
            }
        }
        return Ok(value);
    }
    crate::merge::assert_no_active_merge(&context)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut submitted_commit = None;
    let scoped_submit = !file_arguments.is_empty() || path_list_source.is_some();
    let scoped_reconcile_pathspecs = if scoped_submit && changelist == DEFAULT_CHANGELIST {
        let all_literal = file_arguments.iter().all(|raw| {
            !raw.contains("...")
                && !raw.contains('*')
                && !raw.contains('?')
                && raw.as_str() != "."
                && !raw.replace('\\', "/").ends_with('/')
                && !repo_root.join(raw).is_dir()
                && !invocation_cwd.join(raw).is_dir()
        });
        if all_literal {
            let mut specs = literal_paths.clone();
            let raw_args = file_arguments
                .iter()
                .map(|arg| (*arg).clone())
                .collect::<Vec<_>>();
            if let Ok(resolved) = crate::cli::path_list::resolve_literal_repo_paths(
                &raw_args,
                repo_root,
                invocation_cwd,
            ) {
                specs.extend(resolved);
                if specs.is_empty() {
                    None
                } else {
                    Some(specs)
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    phases.next("submit:lock");
    let submit_result = context
        .store
        .with_submit_lock(&timestamp, |state, submit| {
            reject_native_typed_ownership(state, true)?;
            if preview {
                crate::reconcile::reconcile_pending(&context.repository, state, &timestamp)
                    .map_err(approval::failed)?;
            }
            phases.next("submit:reconcile");
            let check_staged_index = if changelist == DEFAULT_CHANGELIST {
                // WHY: Auto-discovery already scanned HEAD-to-index status; skip the redundant
                // diff_tree_to_index scan when no staged or conflicted entries were observed.
                reconcile_auto_discovered_submit_files(
                    &context,
                    state,
                    &timestamp,
                    scoped_reconcile_pathspecs.as_deref(),
                )?
            } else {
                true
            };
            phases.next("submit:canonicalize");
            canonicalize_submit_paths(&context, state, changelist)?;
            let mut scope = if strict {
                let scope = approval::scope(&context, state, &literal_paths)?;
                if !scope.ready() {
                    if !preview {
                        return Err(approval::mismatch());
                    }
                    let result = scope.report(
                        &context,
                        expected_source.flatten(),
                        prefetched_push.as_ref(),
                        expected_endpoint.as_deref(),
                        None,
                    )?;
                    return Ok((None, false, result));
                }
                Some(scope)
            } else {
                None
            };
            phases.next("submit:select");
            let mut targets = crate::workspace_ops::select_submit_targets(state, changelist)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if let Some(scope) = &scope {
                targets.retain(|target| {
                    scope.includes(&git_relative_path(repo_root, &target.file.workspace_path))
                });
            } else if scoped_submit {
                let mut requested_paths = BTreeSet::new();
                for path in &literal_paths {
                    requested_paths.insert(normalize_workspace_path(path));
                }

                let opened_dir_exists = |relative_dir: &str| {
                    let prefix = format!("{}/", normalize_workspace_path(relative_dir));
                    state.changelists.values().any(|change| {
                        change.files.iter().any(|file| {
                            state_relative_path(repo_root, &file.workspace_path)
                                .starts_with(&prefix)
                        })
                    })
                };
                for raw_argument in &file_arguments {
                    let selector = crate::path_policy::resolve_opened_selector(
                        raw_argument,
                        repo_root,
                        invocation_cwd,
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
                        crate::path_policy::OpenedSelector::Literal(path) => {
                            requested_paths.insert(normalize_workspace_path(&path));
                        }
                        pattern @ crate::path_policy::OpenedSelector::Pattern(_) => {
                            let mut candidates = BTreeSet::new();
                            for change in state.changelists.values() {
                                for file in &change.files {
                                    candidates.insert(state_relative_path(
                                        repo_root,
                                        &file.workspace_path,
                                    ));
                                }
                            }
                            let mut matched = false;
                            for candidate in &candidates {
                                if pattern.matches(candidate) {
                                    requested_paths.insert(normalize_workspace_path(candidate));
                                    matched = true;
                                }
                            }
                            if !matched {
                                if ignore_unopened {
                                    continue;
                                }
                                return Err(CliCommandError::Invalid(format!(
                                    "no opened files match {raw_argument}"
                                )));
                            }
                        }
                    }
                }

                let owned_by_other_named = |state: &PendingState,
                                            requested: &str,
                                            depot_path: &str|
                 -> bool {
                    state.changelists.iter().any(|(name, change)| {
                        name != DEFAULT_CHANGELIST
                            && name != changelist
                            && (change.files.iter().any(|file| {
                                state_relative_path(repo_root, &file.workspace_path)
                                    == normalize_workspace_path(requested)
                            }) || crate::workspace_ops::has_explicit_chunk_owner(
                                state,
                                depot_path,
                                name,
                            ) || crate::workspace_ops::has_explicit_chunk_owner(
                                state,
                                requested,
                                name,
                            ))
                    })
                };

                let target_paths = targets
                    .iter()
                    .map(|target| state_relative_path(repo_root, &target.file.workspace_path))
                    .collect::<std::collections::HashSet<_>>();
                for requested in &requested_paths {
                    if target_paths.contains(&normalize_workspace_path(requested)) {
                        continue;
                    }
                    if ignore_unopened {
                        continue;
                    }
                    let depot_path = format!(
                        "//depot/{}",
                        normalize_workspace_path_preserving_case(requested)
                    );
                    if default_only && owned_by_other_named(state, requested, &depot_path) {
                        continue;
                    }
                    return Err(CliCommandError::Invalid(format!(
                        "file is not opened: {requested}"
                    )));
                }

                targets.retain(|target| {
                    let target_path =
                        normalize_workspace_path(&state_relative_path(repo_root, &target.file.workspace_path));
                    if !requested_paths.contains(&target_path) {
                        return false;
                    }
                    if !default_only {
                        return true;
                    }
                    !owned_by_other_named(
                        state,
                        &target_path,
                        &target.file.depot_path,
                    )
                });
                if targets.is_empty() {
                    return Err(CliCommandError::Failed(
                        "no opened files selected for submit".to_owned(),
                    ));
                }
            }
            let message = match description {
                _ if preview => String::new(),
                Some(value)
                    if !value.trim().is_empty()
                        && !value.eq_ignore_ascii_case(DEFAULT_CHANGELIST) =>
                {
                    value.to_owned()
                }
                Some(_) if changelist == DEFAULT_CHANGELIST => {
                    return Err(CliCommandError::Failed(
                        "submitting the default changelist requires a real description".to_owned(),
                    ));
                }
                Some(value) => value.to_owned(),
                None if changelist == DEFAULT_CHANGELIST => {
                    return Err(CliCommandError::Failed(
                        "submitting the default changelist requires a real description".to_owned(),
                    ));
                }
                None => state
                    .changelists
                    .get(changelist)
                    .map(|value| value.description.clone())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| format!("Submitted from soda CL {changelist}")),
            };
            phases.next("submit:check-staged");
            let staged = if check_staged_index {
                let staged = crate::workspace_ops::staged_opened_files_from_repository(
                    state,
                    &context.repository,
                    Some(changelist),
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                if scoped_submit {
                    let filtered_targets = targets
                        .iter()
                        .map(|target| {
                            normalize_workspace_path(&state_relative_path(
                                repo_root,
                                &target.file.workspace_path,
                            ))
                        })
                        .collect::<BTreeSet<_>>();
                    staged
                        .into_iter()
                        .filter(|opened| {
                            filtered_targets.contains(&normalize_workspace_path(
                                &opened.file.workspace_path,
                            ))
                        })
                        .collect()
                } else {
                    staged
                }
            } else {
                Vec::new()
            };
            if let Some(opened) = staged
                .iter()
                .find(|opened| opened.file.action != "delete")
            {
                return Err(CliCommandError::FailedWithHint {
                    error: format!(
                        "{} - has staged changes in the git index.",
                        opened.file.depot_path
                    ),
                    hint: "Inspect staged content before changing the index; sd doctor fix preserves staged changes. Soda submits changelists, not Git staging.",
                });
            }
            crate::perf::event("submit:files", targets.len());
            let submitted_depot_paths = targets
                .iter()
                .map(|target| target.file.depot_path.clone())
                .collect::<Vec<_>>();
            submit
                .assert_submit_allowed(&submitted_depot_paths)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let mut paths = Vec::with_capacity(targets.len() * 2);
            let mut snapshot_paths = Vec::with_capacity(targets.len() * 2);
            let mut case_moves = Vec::new();
            for target in &targets {
                let rel = git_relative_path(repo_root, &target.file.workspace_path);
                if target.file.action == crate::remove_ops::UNTRACK_ACTION {
                    match context.repository.is_path_ignored(&rel) {
                        Ok(true) => {}
                        Ok(false) => {
                            return Err(CliCommandError::Invalid(format!(
                                "cannot submit keep-local removal '{rel}': path is not ignored"
                            )));
                        }
                        Err(error) => return Err(CliCommandError::Failed(error.to_string())),
                    }
                    paths.push(rel);
                    continue;
                }
                paths.push(rel.clone());
                snapshot_paths.push(rel.clone());
                if target.file.action == "move" {
                    if let Some(moved_from) = target.file.moved_from.as_deref() {
                        let old_rel = git_relative_path(repo_root, moved_from);
                        if scoped_submit && old_rel != rel
                            && crate::workspace::same_workspace_path_for_case_mode(&old_rel, &rel, true)
                        {
                            case_moves.push((old_rel.clone(), rel));
                        }
                        paths.push(old_rel.clone());
                        snapshot_paths.push(old_rel);
                    }
                }
            }
            let pending_paths = targets
                .iter()
                .map(|target| target.file.workspace_path.clone())
                .collect::<Vec<_>>();
            for target in &targets {
                if let Some(checkpoint) = state
                    .ownership
                    .as_ref()
                    .and_then(|ownership| ownership.get(&target.file.depot_path))
                {
                    let head_path = PathBuf::from(git_relative_path(
                        repo_root,
                        target.file.head_workspace_path(),
                    ));
                    let work_path = PathBuf::from(git_relative_path(
                        repo_root,
                        &target.file.workspace_path,
                    ));
                    let head_form = context
                        .repository
                        .read_head_worktree_form(&head_path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(format!(
                                "opened file has no HEAD version for typed ownership submit: {}",
                                target.file.workspace_path
                            ))
                        })?;
                    let worktree = context
                        .repository
                        .read_worktree_bytes(&work_path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(format!(
                                "opened file is missing: {}",
                                target.file.workspace_path
                            ))
                        })?;
                    let regions = crate::chunks::resolve_typed_ownership_regions(
                        checkpoint,
                        &head_form,
                        &worktree,
                    )
                    .map_err(|error| {
                        CliCommandError::Failed(format!(
                            "unsupported typed text regions for {}: {error}",
                            target.file.depot_path
                        ))
                    })?;
                    if regions.iter().any(|region| {
                        matches!(
                            region,
                            crate::chunks::Region::Edit { cl, .. } if cl != changelist
                        )
                    }) {
                        return Err(CliCommandError::Failed(format!(
                            "unsupported typed text regions for {}: native submit cannot yet consume a checkpoint with edits owned by another changelist",
                            target.file.depot_path
                        )));
                    }
                }
            }
            let has_committed_head = context
                .repository
                .optional_head_commit()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                .is_some();
            phases.next("submit:check-head");
            let mut already_at_head = has_committed_head && !strict;
            if already_at_head {
                for target in &targets {
                    let target_rel = git_relative_path(repo_root, &target.file.workspace_path);
                    let path = Path::new(&target_rel);
                    let head_bytes = context
                        .repository
                        .read_head_worktree_form(path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let worktree_bytes = context
                        .repository
                        .read_worktree_bytes(path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let matches_head = match target.file.action.as_str() {
                        "delete" => head_bytes.is_none() && worktree_bytes.is_none(),
                        crate::remove_ops::UNTRACK_ACTION => head_bytes.is_none(),
                        "move" => {
                            let old_rel = git_relative_path(
                                repo_root,
                                target.file.head_workspace_path(),
                            );
                            let old_in_head = context
                                .repository
                                .read_head_worktree_form(Path::new(&old_rel))
                                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                                .is_some();
                            if old_in_head {
                                false
                            } else {
                                match (&head_bytes, &worktree_bytes) {
                                    (Some(head_bytes), Some(worktree_bytes)) => {
                                        let head_mode = context
                                            .repository
                                            .read_head_file_mode(path)
                                            .map_err(|error| {
                                                CliCommandError::Failed(error.to_string())
                                            })?;
                                        let worktree_mode = context
                                            .repository
                                            .read_worktree_file_mode(path)
                                            .map_err(|error| {
                                                CliCommandError::Failed(error.to_string())
                                            })?;
                                        head_bytes == worktree_bytes && head_mode == worktree_mode
                                    }
                                    _ => false,
                                }
                            }
                        }
                        _ => match (&head_bytes, &worktree_bytes) {
                            (Some(head_bytes), Some(worktree_bytes)) => {
                                let head_mode = context
                                    .repository
                                    .read_head_file_mode(path)
                                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                                let worktree_mode = context
                                    .repository
                                    .read_worktree_file_mode(path)
                                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                                head_bytes == worktree_bytes && head_mode == worktree_mode
                            }
                            _ => false,
                        },
                    };
                    if !matches_head {
                        already_at_head = false;
                        break;
                    }
                }
            }
            if already_at_head {
                crate::workspace_ops::remove_submitted_files_with_consumed_siblings(
                    state,
                    changelist,
                    &pending_paths,
                    &pending_paths,
                    &timestamp,
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                submit
                    .write_pending_under_lock(state)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                return Err(CliCommandError::Failed(
                    "changelist already matches HEAD; closed the pending files without a new commit"
                        .to_owned(),
                ));
            }

            context
                .repository
                .require_commit_allowed()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let recheck_endpoint = || {
                crate::workflows::remote_sync::recheck_submit_endpoint(
                    &context,
                    &timestamp,
                    expected_endpoint.as_deref(),
                    if strict { prefetched_push.as_ref() } else { None },
                )
                .map_err(|error| error.to_string())
            };
            phases.next("submit:pre-commit-hook");
            let pre_commit = if preview {
                None
            } else {
                crate::hook_protocol::run_guard_hook_result_with_repository(
                    &context.repository,
                    repo_root,
                    "pre-commit",
                    std::iter::empty::<String>(),
                    Vec::new(),
                )
            };
            if let Some(result) = pre_commit {
                hook_journal.push(result.journal_entry());
                if !result.guard_succeeded() {
                    return Err(CliCommandError::Failed(
                        crate::hook_protocol::format_hook_failure(&result),
                    ));
                }
                recheck_endpoint().map_err(CliCommandError::Failed)?;
            }

            let head = context
                .repository
                .optional_head_commit()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if expected_source.is_some_and(|source| head != source) {
                return Err(CliCommandError::Failed("source HEAD mismatch after submit preflight".to_owned()));
            }
            let submit_target = crate::stream::submit_target(&context, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if submit_target.named_stream.is_some() && head.is_none() {
                return Err(CliCommandError::Failed(
                    "named stream submit requires a committed HEAD".to_owned(),
                ));
            }
            let reference = submit_target.reference.as_str();
            phases.next("submit:read-and-clean");
            let mut changes = Vec::new();
            let mut deleted_paths = Vec::new();
            let mut submitted_worktree_stats = std::collections::HashMap::new();
            let mut known_files = BTreeMap::new();
            let mut clean_session = context.repository.worktree_clean_session();
            let mut carried_ownership = BTreeMap::new();
            let mut unchanged_targets = 0;
            for target in &targets {
                let path = PathBuf::from(git_relative_path(
                    repo_root,
                    &target.file.workspace_path,
                ));
                if target.file.action == "delete" {
                    deleted_paths.push(path.clone());
                    changes.push(crate::git_engine::GitCommitFile::Delete { path });
                    continue;
                }
                if target.file.action == crate::remove_ops::UNTRACK_ACTION {
                    changes.push(crate::git_engine::GitCommitFile::Delete { path });
                    continue;
                }
                if target.file.action == "move" {
                    let moved_from = target.file.moved_from.as_deref().ok_or_else(|| {
                        CliCommandError::Failed(format!(
                            "moved file is missing movedFrom metadata: {}",
                            target.file.workspace_path
                        ))
                    })?;
                    let old_path = PathBuf::from(git_relative_path(repo_root, moved_from));
                    deleted_paths.push(old_path.clone());
                    changes.push(crate::git_engine::GitCommitFile::Delete { path: old_path });
                }
                let head_path = PathBuf::from(git_relative_path(
                    repo_root,
                    target.file.head_workspace_path(),
                ));
                let mut split_file = None;
                let contents = if matches!(target.file.action.as_str(), "edit" | "move") {
                    if let Some(checkpoint) = state
                        .ownership
                        .as_ref()
                        .and_then(|ownership| ownership.get(&target.file.depot_path))
                    {
                        let head_form = context
                            .repository
                            .read_head_worktree_form(&head_path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file has no HEAD version for typed ownership submit: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let worktree = context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file is missing: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let regions = crate::chunks::resolve_typed_ownership_regions(
                            checkpoint,
                            &head_form,
                            &worktree,
                        )
                        .map_err(|error| {
                            CliCommandError::Failed(format!(
                                "unsupported typed text regions for {}: {error}",
                                target.file.depot_path
                            ))
                        })?;
                        if regions.iter().any(|region| {
                            matches!(
                                region,
                                crate::chunks::Region::Edit { cl, .. } if cl != changelist
                            )
                        }) {
                            return Err(CliCommandError::Failed(format!(
                                "unsupported typed text regions for {}: native submit cannot yet consume a checkpoint with edits owned by another changelist",
                                target.file.depot_path
                            )));
                        }
                        crate::chunks::materialize_cl_blob(&regions, changelist)
                    } else {
                    let assignments = state
                        .chunk_ownership
                        .as_ref()
                        .and_then(|ownership| ownership.get(&target.file.depot_path))
                        .cloned()
                        .unwrap_or_default();
                    if assignments.is_empty() {
                        if let Ok(meta) = fs::symlink_metadata(repo_root.join(&path)) {
                            if meta.file_type().is_file() {
                                submitted_worktree_stats.insert(path.clone(), meta);
                            }
                        }
                        context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file is missing: {}",
                                    target.file.workspace_path
                                ))
                            })?
                    } else {
                        let head_form = context
                            .repository
                            .read_head_worktree_form(&head_path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file has no HEAD version for chunk submit: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let worktree = context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file is missing: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let owned = crate::workspace_ops::chunk_carry::materialize_owned(
                            &head_form,
                            &worktree,
                            &assignments,
                            changelist,
                            DEFAULT_CHANGELIST,
                        )
                        .map_err(|hunks| {
                            CliCommandError::Failed(crate::workspace_ops::chunk_carry::edited_hunks_message(
                                &format!("cannot submit changelist '{changelist}'"),
                                &target.file.workspace_path,
                                &hunks,
                            ))
                        })?;
                        split_file = Some((head_form, worktree, assignments));
                        owned
                    }
                    }
                } else {
                    if let Ok(meta) = fs::symlink_metadata(repo_root.join(&path)) {
                        if meta.file_type().is_file() {
                            submitted_worktree_stats.insert(path.clone(), meta);
                        }
                    }
                    context
                        .repository
                        .read_worktree_bytes(&path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(format!(
                                "opened file is missing: {}",
                                target.file.workspace_path
                            ))
                        })?
                };
                let mode = match context
                    .repository
                    .read_worktree_file_mode(&path)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?
                {
                    crate::git_engine::GitFileMode::Regular => 0o100644,
                    crate::git_engine::GitFileMode::Executable => 0o100755,
                    _ => {
                        return Err(CliCommandError::Failed(format!(
                            "submit does not support non-regular file: {}",
                            target.file.workspace_path
                        )));
                    }
                };
                let cleaned = clean_session
                    .clean_worktree_form(&path, &contents)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                if let Some((head_form, worktree, assignments)) = split_file {
                    let head_mode = context
                        .repository
                        .read_head_file_mode(&head_path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let worktree_mode = context
                        .repository
                        .read_worktree_file_mode(&path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    if target.file.action == "edit"
                        && contents == head_form
                        && head_mode == worktree_mode
                    {
                        unchanged_targets += 1;
                    }
                    let new_head = context
                        .repository
                        .worktree_form_from_bytes(&path, &cleaned)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    // WHY: Decide this before the commit. After it, a hunk without an owner is lost.
                    let carried = crate::workspace_ops::chunk_carry::carry_assignments(
                        &head_form,
                        &worktree,
                        &assignments,
                        changelist,
                        DEFAULT_CHANGELIST,
                        &new_head,
                    )
                    .map_err(|hunks| {
                        CliCommandError::Failed(crate::workspace_ops::chunk_carry::joined_hunks_message(
                            changelist,
                            &target.file.workspace_path,
                            &hunks,
                        ))
                    })?;
                    carried_ownership.insert(target.file.depot_path.clone(), carried);
                }
                if let Some(scope) = &mut scope {
                    scope.record(&path, mode, &contents, &cleaned)?;
                }
                // Recorded metadata means that these bytes are the whole worktree file.
                if let Some(metadata) = submitted_worktree_stats.get(&path) {
                    let metadata: &fs::Metadata = metadata;
                    let committed = crate::undo::blob_id(&cleaned)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    known_files.insert(
                        path.to_string_lossy().replace('\\', "/"),
                        crate::snapshot::KnownFile {
                            bytes: contents,
                            metadata: metadata.clone(),
                            committed,
                        },
                    );
                }
                changes.push(crate::git_engine::GitCommitFile::Upsert {
                    path,
                    contents: cleaned,
                    mode,
                });
            }
            clean_session
                .finish()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if !targets.is_empty() && unchanged_targets == targets.len() {
                return Err(CliCommandError::Failed(format!(
                    "changelist '{changelist}' owns no changed lines; inspect `sd chunks` and assign lines with `sd chunk` before submitting"
                )));
            }
            phases.next("submit:approval");
            let approved_tree = if let Some(scope) = scope {
                recheck_endpoint().map_err(CliCommandError::Failed)?;
                let tree = context.repository.candidate_tree(head, &changes, preview)
                    .map_err(approval::failed)?;
                let report = scope.report(
                    &context,
                    head,
                    prefetched_push.as_ref(),
                    expected_endpoint.as_deref(),
                    Some(tree.id),
                )?;
                if preview {
                    return Ok((None, false, report));
                }
                if report["approvalToken"].as_str() != approval_token {
                    return Err(approval::mismatch());
                }
                Some(tree.persist().map_err(approval::failed)?)
            } else {
                None
            };
            let (name, email) = resolve_submit_identity(repo_root, &context.repository)?;
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| {
                    CliCommandError::Failed("system clock is before Unix epoch".to_owned())
                })?
                .as_secs() as i64;
            let signature = GitSignature {
                name,
                email,
                timestamp_seconds: seconds,
                offset_minutes: 0,
            };
            let before_snapshot_path = snapshot_path(
                context.store.workspace_root(),
                &event_id,
                SnapshotLabel::Before,
            )
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            phases.next("submit:undo-before");
            let before = capture_history_snapshot(
                &context,
                state,
                &before_snapshot_path,
                &timestamp,
                Some(snapshot_paths.as_slice()),
                &crate::snapshot::CaptureReuse {
                    files: Some(&known_files),
                    base: None,
                    also: &[],
                },
            )
            .map_err(CliCommandError::Failed)?;
            phases.next("submit:commit");
            let commit = match approved_tree {
                Some(tree) => context.repository.commit_object(
                    tree, head.as_slice(), &message, &signature, &signature,
                ),
                None => context.repository.commit_files(
                    &changes, &message, &signature, &signature,
                ),
            }
            .map_err(approval::failed)?;
            if let Some(source) = expected_source {
                validate_guarded_commit(&context.repository, source, commit, &paths)?;
            }
            phases.next("submit:update-ref");
            let case_only_moves = verified_case_moves(&context.repository, commit, &case_moves)?;
            let old_oid = head
                .map(|oid| oid.to_string())
                .unwrap_or_else(|| git2::Oid::ZERO_SHA1.to_string());
            let new_oid = commit.to_string();
            if let Err(error) = run_reference_transaction_phase(
                &context.repository,
                repo_root,
                "prepared",
                &old_oid,
                &new_oid,
                reference,
                hook_journal,
            )
            .and_then(|()| recheck_endpoint())
            {
                return Err(CliCommandError::Failed(
                    reference_transaction_failure_with_abort(
                        &context.repository,
                        repo_root,
                        &old_oid,
                        &new_oid,
                        reference,
                        error,
                        hook_journal,
                    ),
                ));
            }
            if let Err(error) =
                context
                    .repository
                    .update_reference_cas(reference, commit, head)
            {
                let error = format!("reference-transaction CAS update failed: {error}");
                return Err(CliCommandError::Failed(
                    reference_transaction_failure_with_abort(
                        &context.repository,
                        repo_root,
                        &old_oid,
                        &new_oid,
                        reference,
                        error,
                        hook_journal,
                    ),
                ));
            }
            if submit_target.named_stream.is_none() {
                submitted_commit = Some(commit.to_string());
            } else if let (Some(stream_name), Some(head)) =
                (submit_target.named_stream.as_deref(), head)
            {
                if let Err(error) = crate::stream::record_submitted_head(
                    &context,
                    &timestamp,
                    stream_name,
                    head,
                    commit,
                ) {
                    let message = format!(
                        "could not update current stream {stream_name} after submit: {error}"
                    );
                    return match context
                        .repository
                        .update_reference_cas(reference, head, Some(commit))
                    {
                        Ok(_) => {
                            let message = match context.repository.set_head_detached(head) {
                                Ok(()) => message,
                                Err(rollback_error) => format!(
                                    "{message}; restoring detached HEAD failed: {rollback_error}"
                                ),
                            };
                            Err(CliCommandError::Failed(
                                reference_transaction_failure_with_abort(
                                    &context.repository,
                                    repo_root,
                                    &old_oid,
                                    &new_oid,
                                    reference,
                                    message,
                                    hook_journal,
                                ),
                            ))
                        }
                        Err(reference_error) => {
                            let mut message = format!(
                                "{message}; rolling back reference {reference} failed: {reference_error}"
                            );
                            match context.repository.resolve_reference(reference) {
                                Ok(current) if current.target == Some(commit) => {
                                    submitted_commit = Some(commit.to_string());
                                    if let Err(hook_error) = run_reference_transaction_phase(
                                        &context.repository,
                                        repo_root,
                                        "committed",
                                        &old_oid,
                                        &new_oid,
                                        reference,
                                        hook_journal,
                                    ) {
                                        message.push_str(&format!("; {hook_error}"));
                                    }
                                }
                                Ok(_) => {
                                    if let Err(hook_error) = run_reference_transaction_phase(
                                        &context.repository,
                                        repo_root,
                                        "aborted",
                                        &old_oid,
                                        &new_oid,
                                        reference,
                                        hook_journal,
                                    ) {
                                        message.push_str(&format!("; {hook_error}"));
                                    }
                                }
                                Err(read_error) => {
                                    submitted_commit = Some(commit.to_string());
                                    message.push_str(&format!(
                                        "; reading reference {reference} after rollback failed: {read_error}"
                                    ));
                                }
                            }
                            Err(CliCommandError::Failed(message))
                        }
                    };
                }
                submitted_commit = Some(commit.to_string());
            }
            phases.next("submit:check-deleted-case");
            let mut post_commit_errors = Vec::new();
            let mut index_paths = paths.clone();
            let mut kept_case_paths = Vec::new();
            let deleted_keys = deleted_paths
                .iter()
                .map(|path| normalize_workspace_path(path.to_str().unwrap_or_default()))
                .collect::<std::collections::HashSet<_>>();
            // WHY: One tree walk serves every deleted path. A walk per path made large deletes quadratic.
            let retained = if deleted_keys.is_empty() {
                Ok(Vec::new())
            } else {
                context
                    .repository
                    .list_tree(commit)
                    .map_err(|error| error.to_string())
                    .map(|entries| {
                        entries
                            .into_iter()
                            .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
                            .map(|entry| (normalize_workspace_path(&entry.path), entry.path))
                            .filter(|(key, _)| deleted_keys.contains(key))
                            .collect::<Vec<_>>()
                    })
            };
            for path in &deleted_paths {
                let raw = path.to_str().unwrap_or_default();
                let folded = normalize_workspace_path(raw);
                match &retained {
                    Ok(retained) => {
                        if let Some((_, sibling)) = retained
                            .iter()
                            .find(|(key, sibling)| *key == folded && sibling != raw)
                        {
                            index_paths.push(sibling.clone());
                            kept_case_paths.push(path.clone());
                        }
                    }
                    Err(error) => post_commit_errors.push(format!(
                        "could not check retained case path for {}: {error}",
                        path.display()
                    )),
                }
            }
            phases.next("submit:sync-index");
            if let Err(error) = synchronize_submitted_index(
                &context.repository,
                commit,
                &index_paths,
                &submitted_worktree_stats,
            ) {
                post_commit_errors.push(format!("updating the Git index failed: {error}"));
            }
            phases.next("submit:committed-hook");
            if let Err(error) = run_reference_transaction_phase(
                &context.repository,
                repo_root,
                "committed",
                &old_oid,
                &new_oid,
                reference,
                hook_journal,
            ) {
                post_commit_errors.push(error);
            }
            phases.next("submit:delete-worktree");
            for path in deleted_paths {
                // Windows has one worktree file for both cases. Keep it when the other case remains.
                if kept_case_paths.iter().any(|kept| kept == &path) {
                    continue;
                }
                let worktree_path = repo_root.join(&path);
                if worktree_path.exists() {
                    fs::remove_file(&worktree_path).map_err(|error| {
                        CliCommandError::Failed(format!(
                            "submitted {commit}, but deleting {} failed: {error}",
                            worktree_path.display()
                        ))
                    })?;
                }
            }
            phases.next("submit:update-pending");
            // WHY: consumed_sibling_paths is only inspected against files opened in other changelists.
            let sibling_opened_paths: BTreeSet<String> = state
                .changelists
                .iter()
                .filter(|(name, _)| name.as_str() != changelist)
                .flat_map(|(_, sibling)| sibling.files.iter())
                .map(|file| normalize_workspace_path(&file.workspace_path))
                .collect();
            let consumed_sibling_paths = if sibling_opened_paths.is_empty() {
                Vec::new()
            } else {
                targets
                    .iter()
                    .filter(|target| {
                        sibling_opened_paths
                            .contains(&normalize_workspace_path(&target.file.workspace_path))
                    })
                    .map(|target| {
                        let path = PathBuf::from(git_relative_path(
                            repo_root,
                            &target.file.workspace_path,
                        ));
                        let head_bytes = context
                            .repository
                            .read_head_worktree_form(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        let worktree_bytes = context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        let consumed = if target.file.action == crate::remove_ops::UNTRACK_ACTION {
                            head_bytes.is_none()
                        } else {
                            match (&head_bytes, &worktree_bytes) {
                                (None, None) => true,
                                (Some(head_bytes), Some(worktree_bytes)) => {
                                    head_bytes == worktree_bytes
                                }
                                _ => false,
                            }
                        };
                        if consumed {
                            Ok(Some(target.file.workspace_path.clone()))
                        } else {
                            Ok(None)
                        }
                    })
                    .collect::<Result<Vec<_>, CliCommandError>>()?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
            };
            if let Some(ownership) = state.chunk_ownership.as_mut() {
                for (depot_path, assignments) in carried_ownership {
                    if assignments.is_empty() {
                        ownership.remove(&depot_path);
                    } else {
                        ownership.insert(depot_path, assignments);
                    }
                }
            }
            crate::workspace_ops::remove_submitted_files_with_consumed_siblings(
                state,
                changelist,
                &pending_paths,
                &consumed_sibling_paths,
                &timestamp,
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but pending cleanup failed: {error}"
                ))
            })?;
            // If a chunk-split moved file still has remaining edits in another changelist,
            // HEAD now contains the destination path and no longer contains moved_from.
            let submitted_move_targets: BTreeSet<String> = targets
                .iter()
                .filter(|target| target.file.action == "move")
                .map(|target| normalize_workspace_path(&target.file.workspace_path))
                .collect();
            if !submitted_move_targets.is_empty() {
                for cl_value in state.changelists.values_mut() {
                    for file in &mut cl_value.files {
                        if file.action == "move"
                            && submitted_move_targets
                                .contains(&normalize_workspace_path(&file.workspace_path))
                        {
                            file.action = "edit".to_owned();
                            file.moved_from = None;
                        }
                    }
                }
            }
            submit.write_pending_under_lock(state).map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but pending cleanup failed: {error}"
                ))
            })?;
            submit
                .record_submitted_head_under_lock(&commit.to_string(), &timestamp)
                .map_err(|error| {
                    CliCommandError::Failed(format!(
                        "submitted {commit}, but workspace state update failed: {error}"
                    ))
                })?;
            phases.next("submit:undo-after");
            let after_snapshot_path = snapshot_path(
                context.store.workspace_root(),
                &event_id,
                SnapshotLabel::After,
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but undo snapshot path creation failed: {error}"
                ))
            })?;
            let after = capture_history_snapshot(
                &context,
                state,
                &after_snapshot_path,
                &timestamp,
                Some(snapshot_paths.as_slice()),
                &crate::snapshot::CaptureReuse {
                    files: Some(&known_files),
                    base: Some(&before_snapshot_path),
                    also: &[],
                },
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but capturing the undo after snapshot failed: {error}"
                ))
            })?;
            phases.next("submit:undo-record");
            let retention =
                read_undo_retention(context.store.workspace_root()).map_err(|error| {
                    CliCommandError::Failed(format!(
                        "submitted {commit}, but reading undo retention failed: {error}"
                    ))
                })?;
            record_successful_mutation_with_retention(
                context.store.undo_history_path(),
                context.store.undo_lock_path(),
                context.store.undo_snapshot_root(),
                UndoOperation {
                    extra: BTreeMap::new(),
                    event_id: event_id.clone(),
                    command: "submit".to_owned(),
                    argv: args.to_vec(),
                    worktree: context.worktree.clone(),
                    status: UndoStatus::Ok,
                    recorded_at: timestamp.clone(),
                    before,
                    after,
                    worktree_extra: None,
                    stash: None,
                },
                &timestamp,
                retention,
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but recording undo history failed: {error}"
                ))
            })?;
            if !post_commit_errors.is_empty() {
                return Err(CliCommandError::Failed(format!(
                    "submitted {commit}, but {}",
                    post_commit_errors.join("; ")
                )));
            }

            phases.next("submit:receipt");
            let subject = context
                .repository
                .commit_subject(commit)
                .map_err(|error| {
                    CliCommandError::Failed(format!(
                        "submitted {commit}, but reading commit subject failed: {error}"
                    ))
                })?;
            let parents = context
                .repository
                .commit_parents(commit)
                .map_err(|error| {
                    CliCommandError::Failed(format!(
                        "submitted {commit}, but reading commit parents failed: {error}"
                    ))
                })?
                .into_iter()
                .map(|parent| parent.to_string())
                .collect::<Vec<_>>();
            let committed_paths = paths
                .iter()
                .map(|path| if strict { path.clone() } else { normalize_workspace_path(path) })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            let opened_paths = state
                .changelists
                .values()
                .flat_map(|change| {
                    change
                        .files
                        .iter()
                        .map(|file| state_relative_path(repo_root, &file.workspace_path))
                })
                .map(|path| normalize_workspace_path(&path))
                .collect::<BTreeSet<_>>();
            let remaining_opened = committed_paths
                .iter()
                .filter(|path| {
                    opened_paths.contains(&normalize_workspace_path(path))
                })
                .cloned()
                .collect::<Vec<_>>();

            let has_remaining = !remaining_opened.is_empty();
            let mut receipt = json!({
                "submittedChange": commit.to_string(),
                "commit": commit.to_string(),
                "subject": subject,
                "parents": parents,
                "committedPaths": committed_paths,
                "remainingOpened": remaining_opened,
            });
            if !case_only_moves.is_empty() {
                receipt["caseOnlyMoves"] = Value::Array(case_only_moves);
            }
            Ok((Some(commit), has_remaining, receipt))
        })
        .map_err(|error| map_submit_lock_error(submitted_commit.as_deref(), error))?;
    phases.next("submit:push");
    let (commit, has_remaining, mut receipt) = submit_result?;
    let Some(commit) = commit else {
        return Ok(receipt);
    };
    if push {
        let mut push_args = Vec::new();
        if let Some(binding) = expected_binding {
            push_args.push("-b".to_owned());
            push_args.push(binding);
        }
        if let Some(tip) = expected_tip {
            push_args.push("-e".to_owned());
            push_args.push(tip);
        }
        if let Some(endpoint) = expected_endpoint {
            push_args.extend(["-E".to_owned(), endpoint]);
        }
        if expected_source.is_some() {
            if has_remaining {
                return Err(push_failure(
                    &receipt,
                    "committed paths remain open in another changelist",
                ));
            }
            push_args.extend(["-s".to_owned(), commit.to_string()]);
        }
        push_receipt(
            &context,
            &mut receipt,
            &push_args,
            prefetched_push.as_ref(),
            hook_journal,
        )?;
    }
    Ok(Value::Array(vec![receipt]))
}

fn push_failure(receipt: &Value, error: &str) -> CliCommandError {
    let commit = receipt["commit"].as_str().unwrap_or_default();
    CliCommandError::FailedWithDetail {
        error: format!("submitted {commit}, but push failed: {error}"),
        hint: "Check 'sd push -n' before retrying. Do not resubmit the local commit.",
        detail: json!({ "submit": receipt }).to_string(),
    }
}

/// Runs the push that `-p` asked for, and adds its result to the receipt of the finished commit.
fn push_receipt(
    context: &WorkspaceContext,
    receipt: &mut Value,
    push_args: &[String],
    prefetched: Option<&crate::workflows::remote_sync::PrefetchedRemoteTip>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(), CliCommandError> {
    migrate_workspace_config_version_for_push(&context.repo_root)
        .map_err(|error| push_failure(receipt, &error))?;
    let timestamp = timestamp_now().map_err(|error| push_failure(receipt, &error.message()))?;
    let pushed = crate::workflows::remote_sync::run_push_with_context(
        context,
        &timestamp,
        push_args,
        prefetched,
        hook_journal,
    )
    .map_err(|error| push_failure(receipt, &error.to_string()))?;
    receipt["push"] = match pushed {
        Value::Array(mut data) if data.len() == 1 && data[0].is_object() => data.remove(0),
        pushed => pushed,
    };
    Ok(())
}

fn verified_case_moves(
    repository: &GitRepository,
    commit: git2::Oid,
    moves: &[(String, String)],
) -> Result<Vec<Value>, CliCommandError> {
    if moves.is_empty() {
        return Ok(Vec::new());
    }
    let parents = repository
        .commit_parents(commit)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let [parent] = parents.as_slice() else {
        return Err(CliCommandError::Failed(
            "a case-only move requires a single parent".to_owned(),
        ));
    };
    let has_blob = |oid, path: &str| {
        repository
            .lookup_blob_at(oid, path)
            .map(|blob| blob.is_some())
            .map_err(|error| CliCommandError::Failed(error.to_string()))
    };
    let mut pairs = Vec::with_capacity(moves.len());
    for (before, after) in moves {
        if !has_blob(*parent, before)?
            || has_blob(*parent, after)?
            || has_blob(commit, before)?
            || !has_blob(commit, after)?
        {
            return Err(CliCommandError::Failed(format!(
                "commit tree does not match case-only move '{before}' to '{after}'"
            )));
        }
        pairs.push(json!({ "before": before, "after": after }));
    }
    Ok(pairs)
}

fn validate_guarded_commit(
    repository: &GitRepository,
    source: Option<git2::Oid>,
    commit: git2::Oid,
    paths: &[String],
) -> Result<(), CliCommandError> {
    let parents = repository
        .commit_parents(commit)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    if parents != source.as_slice() {
        return Err(CliCommandError::Failed(
            "source HEAD mismatch in submit parent".to_owned(),
        ));
    }
    // Git tree paths are case-sensitive even when pending workspace identity is not.
    let changed = repository
        .diff_commit_from_first_parent(commit)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
        .into_iter()
        .flat_map(|entry| entry.old_path.into_iter().chain(entry.new_path))
        .collect::<BTreeSet<_>>();
    if changed != paths.iter().cloned().collect() {
        return Err(CliCommandError::Failed(
            "commit paths do not match the selected submit scope".to_owned(),
        ));
    }
    Ok(())
}

fn migrate_workspace_config_version_for_push(repo_root: &Path) -> Result<(), String> {
    let path = repo_root.join(".sd").join("config.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "could not read workspace config {}: {error}",
                path.display()
            ));
        }
    };
    let mut value = match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => value,
        Err(_) => return Ok(()),
    };
    let Some(object) = value.as_object_mut() else {
        return Ok(());
    };
    if object.contains_key("version") {
        return Ok(());
    }
    object.insert("version".to_owned(), serde_json::json!(1));
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| {
        format!(
            "could not serialize workspace config {}: {error}",
            path.display()
        )
    })?;
    std::fs::write(&path, bytes).map_err(|error| {
        format!(
            "could not migrate workspace config {}: {error}",
            path.display()
        )
    })
}

pub(super) fn synchronize_submitted_index(
    repository: &crate::git_engine::GitRepository,
    commit: git2::Oid,
    paths: &[String],
    worktree_stats: &std::collections::HashMap<PathBuf, std::fs::Metadata>,
) -> Result<(), String> {
    // Update only submitted paths so unrelated staged index entries are preserved.
    repository
        .synchronize_committed_index_paths(commit, paths, worktree_stats)
        .map_err(|error| error.to_string())
}

pub(super) fn map_submit_lock_error(
    submitted_commit: Option<&str>,
    error: WorkspaceStoreError,
) -> CliCommandError {
    match (submitted_commit, error) {
        (Some(commit), WorkspaceStoreError::LockRelease(error)) => CliCommandError::Failed(
            format!("submitted {commit}, but releasing the submit lock failed: {error}"),
        ),
        (Some(commit), WorkspaceStoreError::LockCompromised(error)) => CliCommandError::Failed(
            format!("submitted {commit}, but releasing the submit lock failed: {error}"),
        ),
        (_, error) => CliCommandError::Failed(error.to_string()),
    }
}

fn resolve_submit_identity(
    repo_root: &Path,
    repository: &crate::git_engine::GitRepository,
) -> Result<(String, String), CliCommandError> {
    let resolver = crate::config::ConfigResolver::from_platform(
        Some(repo_root.to_path_buf()),
        std::collections::BTreeMap::new(),
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let name = resolve_configured_identity_value(
        &resolver,
        repository,
        crate::config::ConfigKey::UserName,
        "user.name",
        "repository user.name is not configured",
    )?;
    let email = resolve_configured_identity_value(
        &resolver,
        repository,
        crate::config::ConfigKey::UserEmail,
        "user.email",
        "repository user.email is not configured",
    )?;
    Ok((name, email))
}

fn resolve_configured_identity_value(
    resolver: &crate::config::ConfigResolver,
    repository: &crate::git_engine::GitRepository,
    key: crate::config::ConfigKey,
    git_key: &str,
    missing_message: &str,
) -> Result<String, CliCommandError> {
    // WHY: ConfigKey::UserName falls back to the built-in default "soda" for pack metadata, and libgit2 preserves XDG, worktreeConfig, and onbranch Git fallback.
    if let Some(entry) = resolver
        .resolve(key)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
        .filter(|entry| {
            entry.source != crate::config::ConfigSource::Default && !entry.value.trim().is_empty()
        })
    {
        return Ok(entry.value);
    }
    repository
        .config_value(git_key)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| CliCommandError::Failed(missing_message.to_owned()))
}
