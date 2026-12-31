use super::*;

#[derive(Debug, Clone)]
pub(crate) struct ResolvedRemoteTip {
    pub remote: String,
    pub branch: String,
    pub tip: Option<Oid>,
    pub sibling_heads: Vec<Oid>,
    pub head: Option<Oid>,
    pub push_endpoint: Option<String>,
    pub push_endpoint_id: Option<String>,
}

pub(crate) enum TipSource {
    Fetch,
    Push,
    NewBranch,
    Automatic,
    Tracking,
    Explicit,
}

pub(super) fn display_endpoint(endpoint: &str) -> String {
    if endpoint.contains("://") {
        return crate::transport_trace::redact_url(endpoint);
    }
    if let Some((host, path)) = endpoint.split_once(':') {
        if !host.contains(['/', '\\']) {
            if let Some((_, host)) = host.rsplit_once('@') {
                return format!("{host}:{path}");
            }
        }
    }
    endpoint.to_owned()
}

fn inspection_failed(error: impl std::fmt::Display) -> RemoteSyncError {
    RemoteSyncError::Publication(
        "inspectionFailed",
        crate::transport_trace::redact_text(&error.to_string()),
    )
}

fn publication_endpoint(
    context: &WorkspaceContext,
    name: &str,
    expected: Option<&str>,
) -> Result<PublicationEndpoint, RemoteSyncError> {
    validate_remote(context, name).map_err(inspection_failed)?;
    let remote = context
        .repository
        .publication_remote(name)
        .map_err(inspection_failed)?;
    let mut endpoint = PublicationEndpoint::resolve(remote).map_err(inspection_failed)?;
    endpoint
        .apply_redirect_policy(&context.repository)
        .map_err(inspection_failed)?;
    match expected {
        Some(id) => endpoint.require_id(id).ok_or_else(|| {
            RemoteSyncError::Publication(
                "refused",
                "push endpoint mismatch: inspect the destination again with 'sd push -n'"
                    .to_owned(),
            )
        }),
        None => Ok(endpoint),
    }
}

pub(crate) fn recheck_submit_endpoint(
    context: &WorkspaceContext,
    timestamp: &str,
    expected: Option<&str>,
    approved: Option<&PrefetchedRemoteTip>,
) -> Result<(), RemoteSyncError> {
    if let Some(id) = expected {
        // Hooks can change the binding or its URL. Never fetch under the submit lock.
        let remote = if let Some(prior) = approved {
            bound_target(context, timestamp, Some((&prior.remote, &prior.branch)))?.remote
        } else {
            resolve_target(context, timestamp, None, None, false, false)?.remote
        };
        publication_endpoint(context, &remote, Some(id))?;
    }
    Ok(())
}

fn inspect_publication(
    context: &WorkspaceContext,
    remote: &str,
    branch: &str,
    endpoint: &PublicationEndpoint,
) -> Result<Option<Oid>, RemoteSyncError> {
    crate::progress::phase("Inspecting push destination");
    context
        .repository
        .publication_tip(remote, endpoint, branch)
        .map_err(inspection_failed)
}

pub(crate) fn resolve_remote_tip_with_context(
    context: &WorkspaceContext,
    timestamp: &str,
    expected_binding: Option<&str>,
    source: TipSource,
    bound_only: bool,
) -> Result<ResolvedRemoteTip, RemoteSyncError> {
    let options = PushOptions {
        expected_binding: expected_binding.map(str::to_owned),
        ..Default::default()
    };
    let target = if bound_only {
        let expected = expected_binding
            .map(|value| resolve_expected_binding(context, timestamp, value))
            .transpose()?;
        bound_target(
            context,
            timestamp,
            expected
                .as_ref()
                .map(|(remote, branch)| (remote.as_str(), branch.as_str())),
        )?
    } else {
        resolve_push_target(context, timestamp, &options)?.into()
    };
    let mut push_endpoint = None;
    let mut push_endpoint_id = None;
    let mut sibling_heads = Vec::new();
    let tip = match source {
        TipSource::Explicit => None,
        TipSource::Fetch => {
            validate_remote(context, &target.remote)?;
            fetch_branch(&context.repository, &target.remote, &target.branch)?
        }
        TipSource::Push | TipSource::NewBranch | TipSource::Automatic => {
            let endpoint = publication_endpoint(context, &target.remote, None)?;
            let tip = if matches!(source, TipSource::Push) {
                inspect_publication(context, &target.remote, &target.branch, &endpoint)?
            } else {
                let heads = context
                    .repository
                    .publication_heads(&target.remote, &endpoint)
                    .map_err(inspection_failed)?;
                match heads.iter().find(|(branch, _)| branch == &target.branch) {
                    Some(_) if matches!(source, TipSource::NewBranch) => {
                        return Err(RemoteSyncError::Failed(
                            "history -u -x requires an absent remote branch; use history -u"
                                .to_owned(),
                        ));
                    }
                    Some((_, oid)) => Some(*oid),
                    None => {
                        sibling_heads = heads.into_iter().map(|(_, oid)| oid).collect();
                        None
                    }
                }
            };
            push_endpoint = Some(display_endpoint(&endpoint.url));
            push_endpoint_id = endpoint.id;
            tip
        }
        TipSource::Tracking => {
            if context.repository.has_remote(&target.remote)? {
                let remote = context.repository.publication_remote(&target.remote)?;
                if remote
                    .push_url
                    .as_ref()
                    .is_some_and(|url| url != &remote.fetch_url)
                {
                    return Err(RemoteSyncError::Failed("history -l cannot use a fetch tracking ref for a different push endpoint; specify -r or use live history".to_owned()));
                }
                push_endpoint = Some(display_endpoint(&remote.fetch_url));
            }
            match context
                .repository
                .resolve_commitish(&format!("refs/remotes/{}/{}", target.remote, target.branch))
            {
                Ok(oid) => Some(oid),
                Err(GitRepositoryError::Reference(details)) if details.code == "NotFound" => None,
                Err(error) => return Err(git_error(error)),
            }
        }
    };
    Ok(ResolvedRemoteTip {
        remote: target.remote,
        branch: target.branch,
        tip,
        sibling_heads,
        head: target.head,
        push_endpoint,
        push_endpoint_id,
    })
}

pub(super) fn rebase_unbound_stream(
    context: &WorkspaceContext,
    timestamp: &str,
    request: LocalRebase<'_>,
    pending: &mut PendingState,
) -> Result<Outcome, RemoteSyncError> {
    let LocalRebase {
        binding,
        branch,
        remote,
        stream_ref,
        old_head,
        base,
        action,
    } = request;
    refuse_nested_repository_overwrite(context, base)?;
    let carried = capture_carried_worktree(context, pending)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let conflict_path = paths.conflicts_path(&context.worktree);
    let (previous_conflicts, _) = conflicts::read_conflict_store(&conflict_path)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if !previous_conflicts.conflicts.is_empty() {
        return Err(RemoteSyncError::Failed(
            "cannot reconcile a named stream while carried conflicts are unresolved".to_owned(),
        ));
    }
    let previous_conflict_bytes = read_optional_file(&conflict_path)?;
    let pending_path = context.store.pending_path();
    let previous_pending_bytes = read_optional_file(&pending_path)?;
    let mut next_pending = pending.clone();
    for changelist in next_pending.changelists.values_mut() {
        for file in &mut changelist.files {
            let path = context.repo_root.join(&file.workspace_path);
            if carried
                .iter()
                .any(|carried| path == context.repo_root.join(&carried.path))
            {
                // The TypeScript reader keys automatic opens by absolute workspace path.
                // Preserve the existing revision and timestamps instead of reopening the file.
                file.workspace_path = path.to_string_lossy().into_owned();
            }
        }
    }
    let old_base = context
        .repository
        .merge_base(old_head, base)
        .map_err(git_error)?;

    if action != "fast-forward" {
        context
            .repository
            .require_commit_allowed()
            .map_err(git_error)?;
    }
    for file in &carried {
        if let Err(error) = clean_carried_file(context, old_head, file) {
            let rollback = restore_carried_files(context, &carried);
            return Err(combine_remote_failure(
                "could not clean pending work before named-stream rebase",
                error,
                rollback,
            ));
        }
    }

    let rebase_result = if action == "fast-forward" {
        context.repository.checkout_detached(base)
    } else {
        context.repository.rebase_onto(base, old_base, "HEAD")
    };
    if let Err(error) = rebase_result {
        let mut rollback = Vec::new();
        if let Err(abort_error) = context.repository.rebase_abort() {
            rollback.push(format!("aborting rebase failed: {abort_error}"));
        }
        rollback.extend(rollback_unbound_worktree(
            context,
            old_head,
            &carried,
            &conflict_path,
            previous_conflict_bytes.as_deref(),
            &pending_path,
            previous_pending_bytes.as_deref(),
        ));
        return Err(combine_remote_failure(
            "named-stream rebase failed",
            error.to_string(),
            rollback,
        ));
    }

    let new_head = context.repository.head_commit().map_err(git_error)?;
    let conflict_count = match reapply_carried_worktree(
        context,
        old_head,
        &carried,
        timestamp,
        &conflict_path,
        &previous_conflicts.extra,
    ) {
        Ok(count) => count,
        Err(error) => {
            let rollback = rollback_unbound_worktree(
                context,
                old_head,
                &carried,
                &conflict_path,
                previous_conflict_bytes.as_deref(),
                &pending_path,
                previous_pending_bytes.as_deref(),
            );
            return Err(combine_remote_failure(
                "could not carry pending work across named-stream rebase",
                error.to_string(),
                rollback,
            ));
        }
    };

    if next_pending != *pending {
        if let Err(error) = crate::workspace_store::WorkspaceStore::write_pending_to_path(
            &pending_path,
            &next_pending,
        ) {
            let rollback = rollback_unbound_worktree(
                context,
                old_head,
                &carried,
                &conflict_path,
                previous_conflict_bytes.as_deref(),
                &pending_path,
                previous_pending_bytes.as_deref(),
            );
            return Err(combine_remote_failure(
                "could not record carried pending paths",
                error.to_string(),
                rollback,
            ));
        }
    }

    if let Err(error) =
        context
            .repository
            .update_reference_cas(stream_ref, new_head, Some(old_head))
    {
        let rollback = rollback_unbound_worktree(
            context,
            old_head,
            &carried,
            &conflict_path,
            previous_conflict_bytes.as_deref(),
            &pending_path,
            previous_pending_bytes.as_deref(),
        );
        return Err(combine_remote_failure(
            "could not update the named-stream reference after rebase",
            error.to_string(),
            rollback,
        ));
    }
    if let Err(error) =
        stream::record_rebased_head(context, timestamp, &binding.name, old_head, new_head)
    {
        let mut rollback = Vec::new();
        if let Err(reference_error) =
            context
                .repository
                .update_reference_cas(stream_ref, old_head, Some(new_head))
        {
            rollback.push(format!(
                "restoring named-stream reference failed: {reference_error}"
            ));
        }
        rollback.extend(rollback_unbound_worktree(
            context,
            old_head,
            &carried,
            &conflict_path,
            previous_conflict_bytes.as_deref(),
            &pending_path,
            previous_pending_bytes.as_deref(),
        ));
        return Err(combine_remote_failure(
            "could not record the rebased named-stream tip",
            error.to_string(),
            rollback,
        ));
    }
    *pending = next_pending;

    let status = if action == "fast-forward" {
        "fast-forward"
    } else {
        "rebased"
    };
    let pulled = context
        .repository
        .rev_list_count(old_head, base)
        .map_err(git_error)?;
    let commits = incoming_commits(&context.repository, old_head, base)?;
    let files_changed = context
        .repository
        .diff_commits(old_head, new_head)
        .map_err(git_error)?
        .len();
    unbound_stream_outcome(
        context,
        binding,
        remote,
        branch,
        UnboundComparison {
            base,
            previous_tip: old_head,
            head: new_head,
            status,
            action: Some(action),
            pulled,
            conflicts: conflict_count,
            commits,
            files_changed,
        },
    )
}

/// The rebase writes files without the checkout guard, so it needs its own nested-repository check.
pub(super) fn refuse_nested_repository_overwrite(
    context: &WorkspaceContext,
    incoming: Oid,
) -> Result<(), RemoteSyncError> {
    let blocked = context
        .repository
        .changes_blocking_update(Some(incoming))
        .map_err(git_error)?
        .into_iter()
        .filter(|path| crate::git_engine::is_nested_repository_entry(path))
        .collect::<Vec<_>>();
    if blocked.is_empty() {
        return Ok(());
    }
    Err(RemoteSyncError::Failed(format!(
        "incoming files would overwrite a separate Git repository: {}",
        blocked.join(", ")
    )))
}

pub(super) fn capture_carried_worktree(
    context: &WorkspaceContext,
    pending: &PendingState,
) -> Result<Vec<CarriedWorktreeFile>, RemoteSyncError> {
    crate::snapshot::assert_native_ownership_supported(pending).map_err(RemoteSyncError::Failed)?;
    let mut carried = Vec::new();
    for entry in context.repository.worktree_status().map_err(git_error)? {
        if entry.ignored || crate::git_engine::is_nested_repository_entry(&entry.path) {
            continue;
        }
        if entry.conflicted {
            return Err(RemoteSyncError::Failed(format!(
                "cannot rebase with an unresolved Git index conflict at {}",
                entry.path
            )));
        }
        if !entry.staged.is_empty() {
            return Err(RemoteSyncError::Failed(format!(
                "cannot carry staged changes across a named-stream rebase at {}",
                entry.path
            )));
        }
        if entry.worktree.is_empty() {
            continue;
        }
        if entry
            .worktree
            .iter()
            .any(|kind| matches!(kind, ChangeKind::Renamed | ChangeKind::TypeChanged))
        {
            return Err(RemoteSyncError::Failed(format!(
                "cannot carry renamed or type-changed worktree path {} across a named-stream rebase",
                entry.path
            )));
        }

        let path = Path::new(&entry.path);
        let base_mode = context
            .repository
            .read_head_file_mode(path)
            .map_err(git_error)?;
        let ours_mode = context
            .repository
            .read_worktree_file_mode(path)
            .map_err(git_error)?;
        if base_mode == GitFileMode::Symlink || ours_mode == GitFileMode::Symlink {
            return Err(RemoteSyncError::Failed(format!(
                "cannot carry symlink changes across a named-stream rebase at {}",
                entry.path
            )));
        }
        if base_mode == GitFileMode::Directory || ours_mode == GitFileMode::Directory {
            return Err(RemoteSyncError::Failed(format!(
                "cannot carry a directory path across a named-stream rebase at {}",
                entry.path
            )));
        }
        let base = context
            .repository
            .read_head_worktree_form(path)
            .map_err(git_error)?;
        let ours = context
            .repository
            .read_worktree_bytes(path)
            .map_err(git_error)?;
        if base == ours && base_mode == ours_mode {
            continue;
        }
        let mut cls = pending
            .changelists
            .iter()
            .filter(|(_, changelist)| {
                changelist.files.iter().any(|file| {
                    context.repo_root.join(&file.workspace_path)
                        == context.repo_root.join(&entry.path)
                })
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        if cls.is_empty() {
            cls.push(crate::workspace::DEFAULT_CHANGELIST.to_owned());
        }
        carried.push(CarriedWorktreeFile {
            path: entry.path,
            cls,
            base,
            ours,
            base_mode,
            ours_mode,
        });
    }
    Ok(carried)
}

pub(super) fn clean_carried_file(
    context: &WorkspaceContext,
    old_head: Oid,
    file: &CarriedWorktreeFile,
) -> Result<(), String> {
    if file.base.is_some() {
        context
            .repository
            .checkout_path(old_head, &file.path)
            .map_err(|error| error.to_string())
    } else {
        merge::materialize_write(&context.repo_root, &file.path, None, None)
            .map_err(|error| error.to_string())?;
        context
            .repository
            .remove_path(&file.path)
            .map_err(|error| error.to_string())
    }
}

pub(super) fn reapply_carried_worktree(
    context: &WorkspaceContext,
    old_head: Oid,
    carried: &[CarriedWorktreeFile],
    timestamp: &str,
    conflict_path: &Path,
    extra: &std::collections::BTreeMap<String, Value>,
) -> Result<usize, RemoteSyncError> {
    // The pending edit is the user's own work, so it is the current side, as in a pull of commits.
    let side = |name: &str, current: bool, commit: Oid| conflicts::SideRef {
        r#ref: name.to_owned(),
        name: name.to_owned(),
        kind: "commit".to_owned(),
        location: "local".to_owned(),
        current,
        commit: commit.to_string(),
        extra: std::collections::BTreeMap::new(),
    };
    let new_head = context.repository.head_commit().map_err(git_error)?;
    let head_side = side(&new_head.to_string(), false, new_head);
    let pending_side = side("pending", true, old_head);
    let mut results = Vec::with_capacity(carried.len());
    let mut conflict_records = Vec::new();
    for file in carried {
        let head_bytes = context
            .repository
            .read_head_worktree_form(&file.path)
            .map_err(git_error)?;
        let head_mode = context
            .repository
            .read_head_file_mode(&file.path)
            .map_err(git_error)?;
        let (bytes, marker_bytes) = merge_carried_file(file, head_bytes.as_deref())?;
        let mode = file_mode_number(if file.ours.is_some() {
            file.ours_mode
        } else {
            head_mode
        });
        let conflict = marker_bytes.as_deref().map(|markers| {
            let record = conflicts::CarriedConflict {
                path: file.path.clone(),
                current_ref: Some(pending_side.clone()),
                other_ref: Some(head_side.clone()),
                cls: file.cls.clone(),
                base: encode_optional_base64(file.base.as_deref()),
                ours: encode_optional_base64(file.ours.as_deref()),
                theirs: encode_optional_base64(head_bytes.as_deref()),
                base_mode: file_mode_name(file.base_mode),
                ours_mode: file_mode_name(file.ours_mode),
                theirs_mode: file_mode_name(head_mode),
                materialized: Some(conflicts::encode_base64(markers)),
                view_flushed: Some(false),
                created_at: timestamp.to_owned(),
                origin: Some("stream-rebase".to_owned()),
                triple_hash: Some(conflicts::conflict_chunk_id(
                    file.base.as_deref(),
                    file.ours.as_deref(),
                    head_bytes.as_deref(),
                )),
                decisions: None,
                extra: std::collections::BTreeMap::new(),
            };
            record
        });
        if let Some(record) = &conflict {
            conflict_records.push(record.clone());
        }
        results.push(CarriedFileResult {
            path: file.path.clone(),
            bytes: marker_bytes.or(bytes),
            mode,
        });
    }

    write_carried_conflicts(conflict_path, conflict_records.clone(), extra)?;
    for result in &results {
        merge::materialize_write(
            &context.repo_root,
            &result.path,
            result.bytes.as_deref(),
            result.mode,
        )
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    }
    for record in &mut conflict_records {
        record.view_flushed = Some(true);
    }
    write_carried_conflicts(conflict_path, conflict_records.clone(), extra)?;
    Ok(conflict_records.len())
}

pub(super) type CarriedMergeBytes = (Option<Vec<u8>>, Option<Vec<u8>>);

pub(super) fn merge_carried_file(
    file: &CarriedWorktreeFile,
    head: Option<&[u8]>,
) -> Result<CarriedMergeBytes, RemoteSyncError> {
    if file.ours.as_deref() == head {
        return Ok((file.ours.clone(), None));
    }
    if file.base.as_deref() == head {
        return Ok((file.ours.clone(), None));
    }
    let base = file.base.as_deref().unwrap_or_default();
    let pending = file.ours.as_deref().unwrap_or_default();
    let head = head.unwrap_or_default();
    let mut ancestor = MergeFileInput::new();
    ancestor.content(base).path(Path::new("base"));
    let mut head_input = MergeFileInput::new();
    head_input.content(head).path(Path::new("incoming"));
    let mut pending_input = MergeFileInput::new();
    pending_input.content(pending).path(Path::new("current"));
    let mut options = git2::MergeFileOptions::new();
    let result = git2::merge_file(&ancestor, &pending_input, &head_input, Some(&mut options))
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    let bytes = result.content().to_vec();
    if result.is_automergeable() {
        Ok((Some(bytes), None))
    } else if bytes.is_empty() {
        // A binary file has no marker view, so the local bytes stay in the worktree.
        Ok((None, Some(pending.to_vec())))
    } else {
        Ok((None, Some(bytes)))
    }
}

pub(super) fn write_carried_conflicts(
    path: &Path,
    conflicts: Vec<conflicts::CarriedConflict>,
    extra: &std::collections::BTreeMap<String, Value>,
) -> Result<(), RemoteSyncError> {
    conflicts::write_conflict_store_state(
        path,
        &conflicts::CarriedConflictStore {
            version: conflicts::CONFLICTS_VERSION,
            conflicts,
            extra: extra.clone(),
        },
    )
    .map_err(|error| RemoteSyncError::Failed(error.to_string()))
}

pub(super) fn rollback_unbound_worktree(
    context: &WorkspaceContext,
    old_head: Oid,
    carried: &[CarriedWorktreeFile],
    conflict_path: &Path,
    previous_conflicts: Option<&[u8]>,
    pending_path: &Path,
    previous_pending: Option<&[u8]>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if let Err(error) = context.repository.checkout_detached(old_head) {
        errors.push(format!("restoring HEAD and index failed: {error}"));
    }
    errors.extend(restore_carried_files(context, carried));
    if let Err(error) = restore_optional_file(conflict_path, previous_conflicts) {
        errors.push(format!("restoring conflict sidecar failed: {error}"));
    }
    if let Err(error) = restore_optional_file(pending_path, previous_pending) {
        errors.push(format!("restoring pending sidecar failed: {error}"));
    }
    errors
}

pub(super) fn restore_carried_files(
    context: &WorkspaceContext,
    carried: &[CarriedWorktreeFile],
) -> Vec<String> {
    carried
        .iter()
        .filter_map(|file| {
            merge::materialize_write(
                &context.repo_root,
                &file.path,
                file.ours.as_deref(),
                file_mode_number(file.ours_mode),
            )
            .err()
            .map(|error| format!("restoring {} failed: {error}", file.path))
        })
        .collect()
}

pub(super) fn read_optional_file(path: &Path) -> Result<Option<Vec<u8>>, RemoteSyncError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(RemoteSyncError::Failed(format!(
            "could not read {}: {error}",
            path.display()
        ))),
    }
}

pub(super) fn restore_optional_file(path: &Path, bytes: Option<&[u8]>) -> Result<(), String> {
    match bytes {
        Some(bytes) => std::fs::write(path, bytes),
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        },
    }
    .map_err(|error| format!("{}: {error}", path.display()))
}

pub(super) fn combine_remote_failure(
    label: &str,
    error: String,
    rollback: Vec<String>,
) -> RemoteSyncError {
    if rollback.is_empty() {
        RemoteSyncError::Failed(format!("{label}: {error}"))
    } else {
        RemoteSyncError::Failed(format!(
            "{label}: {error}; rollback failed: {}",
            rollback.join("; ")
        ))
    }
}

pub(super) fn encode_optional_base64(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(conflicts::encode_base64)
}

pub(super) fn file_mode_number(mode: GitFileMode) -> Option<i32> {
    match mode {
        GitFileMode::Regular => Some(0o100644),
        GitFileMode::Executable => Some(0o100755),
        GitFileMode::Symlink => Some(0o120000),
        GitFileMode::Directory | GitFileMode::Missing => None,
    }
}

pub(super) fn file_mode_name(mode: GitFileMode) -> Option<String> {
    file_mode_number(mode).map(|mode| format!("{mode:06o}"))
}

pub(crate) struct PrefetchedRemoteTip {
    pub(crate) remote: String,
    pub(crate) branch: String,
    pub(crate) tip: Option<Oid>,
    pub(super) binding: Option<stream::StreamBinding>,
    pub(super) endpoint: String,
    pub(super) publication: bool,
}

impl PrefetchedRemoteTip {
    pub(crate) fn display_url(&self) -> String {
        display_endpoint(&self.endpoint)
    }
}

pub(crate) fn run_push_with_context(
    context: &WorkspaceContext,
    timestamp: &str,
    args: &[String],
    prefetched_remote: Option<&PrefetchedRemoteTip>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, RemoteSyncError> {
    crate::config::require_push_allowed(&context.repository.info().common_git_dir)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    let options = parse_push(args)?;
    run_push(context, timestamp, options, prefetched_remote, hook_journal)
}

pub(super) fn push_core(
    context: &WorkspaceContext,
    timestamp: &str,
    options: &PushOptions,
    prefetched_remote: Option<&PrefetchedRemoteTip>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(Outcome, PublicationEndpoint), RemoteSyncError> {
    let target = match prefetched_remote.and_then(|entry| entry.binding.clone()) {
        Some(binding) => resolve_target_with_binding(
            context,
            binding,
            options.remote.as_deref(),
            options.branch.as_deref(),
            options.branch.is_some(),
            false,
        )?,
        None => resolve_target(
            context,
            timestamp,
            options.remote.as_deref(),
            options.branch.as_deref(),
            options.branch.is_some(),
            false,
        )?,
    };
    check_source(options.expected_source, target.ours)?;
    if let Some(value) = &options.expected_binding {
        let (expected_remote, expected_branch) =
            resolve_expected_binding(context, timestamp, value)?;
        if target.remote != expected_remote || target.branch != expected_branch {
            return Err(RemoteSyncError::Failed(format!(
                "push binding mismatch: expected {expected_remote}/{expected_branch}, actual {}/{}",
                target.remote, target.branch
            )));
        }
    }
    if target.stream == DEFAULT_STREAM && options.branch.is_some() {
        return Err(RemoteSyncError::Invalid(
            "'push <branch>' is only valid for a named stream".to_owned(),
        ));
    }
    if target.stream == DEFAULT_STREAM && options.target.is_some() {
        return Err(RemoteSyncError::Invalid(
            "'-t' is only valid for a named stream".to_owned(),
        ));
    }
    let mut endpoint = publication_endpoint(
        context,
        &target.remote,
        options.expected_endpoint.as_deref(),
    )?;
    let remote_tip = match prefetched_remote {
        Some(entry)
            if entry.remote == target.remote
                && entry.branch == target.branch
                && entry.endpoint == endpoint.url =>
        {
            entry.tip
        }
        Some(entry) if entry.publication => {
            return Err(RemoteSyncError::Failed(
                "push destination changed after submit preflight".to_owned(),
            ))
        }
        // A real push refreshes the fetch tracking ref even on remote drift,
        // but a separate publication destination must never populate that ref.
        _ if !options.preview
            && !endpoint.split
            && !endpoint.no_redirects
            && options.expected_endpoint.is_none() =>
        {
            fetch_branch(&context.repository, &target.remote, &target.branch)?
        }
        _ => inspect_publication(context, &target.remote, &target.branch, &endpoint)?,
    };
    // INVARIANT: A push to a repository on a local or network path always goes through Git's own
    // receive step with a lease. The local transport of libgit2 writes the branch without a
    // comparison, so one of two pushes at the same time would remove the commit of the other.
    if endpoint.id.is_some()
        || options.expected_tip.is_some()
        || options.expected_source.is_some()
        || options.expected_binding.is_some()
        || options.expected_endpoint.is_some()
        || options.force
    {
        endpoint.local_lease = Some(remote_tip.unwrap_or(Oid::ZERO_SHA1));
    }
    let outcome = push_to(
        context,
        timestamp,
        options,
        target,
        &endpoint,
        remote_tip,
        hook_journal,
    )?;
    Ok((outcome, endpoint))
}

fn push_to(
    context: &WorkspaceContext,
    timestamp: &str,
    options: &PushOptions,
    target: StreamTarget,
    endpoint: &PublicationEndpoint,
    remote_tip: Option<Oid>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Outcome, RemoteSyncError> {
    let Some(remote_tip) = remote_tip else {
        if let Some(expected) = options.expected_tip {
            if expected != ExpectedTip::Absent {
                return Err(RemoteSyncError::Failed(format!(
                    "push lease mismatch: expected an existing remote tip {}, but {}/{} is absent",
                    expected.oid(),
                    target.remote,
                    target.branch
                )));
            }
        }
        let pushed = commit_count_from_root(context, target.ours)?;
        let commits = context
            .repository
            .list_commits(Some(target.ours), pushed)
            .map_err(git_error)?
            .into_iter()
            .map(|commit| PulledCommit {
                sha: commit.oid.to_string(),
                subject: commit.summary,
            })
            .collect();
        let files_changed = context
            .repository
            .list_tree(target.ours)
            .map_err(git_error)?
            .len();
        if options.preview {
            return Ok(Outcome {
                status: "preview".to_owned(),
                stream: target.stream,
                remote: target.remote,
                branch: target.branch,
                target_ref: target.target_ref,
                previous_tip: target.ours,
                ours: target.ours,
                theirs: None,
                ahead: pushed,
                behind: 0,
                pulled: 0,
                pushed: 0,
                conflicts: 0,
                commits,
                files_changed,
                action: Some(
                    if options.force {
                        "force-with-lease"
                    } else {
                        "create"
                    }
                    .to_owned(),
                ),
                integration: None,
            });
        }
        run_pre_push_guard(context, &target, &endpoint.url, None, hook_journal)?;
        let lease = match options.expected_tip {
            Some(expected) => Some(expected.oid()),
            None => options.force.then_some(Oid::ZERO_SHA1),
        };
        push_ref_checked(context, &target, endpoint, options.force, lease)?;
        stream::record_published(
            context,
            timestamp,
            &target.remote,
            &target.branch,
            &target.ours.to_string(),
            options.target.as_deref(),
        )
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        return Ok(Outcome {
            status: "published".to_owned(),
            stream: target.stream,
            remote: target.remote,
            branch: target.branch,
            target_ref: target.target_ref,
            previous_tip: target.ours,
            ours: target.ours,
            theirs: None,
            ahead: pushed,
            behind: 0,
            pulled: 0,
            pushed,
            conflicts: 0,
            commits,
            files_changed,
            action: Some("create".to_owned()),
            integration: None,
        });
    };

    if let Some(expected) = options.expected_tip {
        if expected != ExpectedTip::Commit(remote_tip) {
            return Err(RemoteSyncError::Failed(format!(
                "push lease mismatch: expected {}, actual {}/{} tip {}",
                expected.oid(),
                target.remote,
                target.branch,
                remote_tip
            )));
        }
    }

    crate::progress::phase("Comparing local and remote history");
    let repository = &context.repository;
    let (ahead, behind) = if remote_tip == target.ours {
        (0, 0)
    } else {
        repository
            .ahead_behind(target.ours, remote_tip)
            .map_err(git_error)?
    };
    let same_target = target.lease_allowed
        && target
            .last_pushed_tip
            .map(|tip| tip == remote_tip)
            .unwrap_or(false);
    let action = if remote_tip == target.ours {
        "up-to-date"
    } else if options.force {
        "force-with-lease"
    } else if behind == 0 {
        "fast-forward"
    } else if same_target && options.expected_tip.is_none() {
        "force-with-lease"
    } else {
        "refuse"
    };

    let push_commits = if ahead > 0 {
        incoming_commits(repository, remote_tip, target.ours)?
    } else {
        Vec::new()
    };
    let push_files_changed = if action == "up-to-date" {
        0
    } else if action == "force-with-lease" || action == "fast-forward" {
        repository
            .diff_commits(remote_tip, target.ours)
            .map_err(git_error)?
            .len()
    } else {
        incoming_files_changed(repository, remote_tip, target.ours)?
    };

    if options.preview {
        return Ok(Outcome {
            status: "preview".to_owned(),
            stream: target.stream,
            remote: target.remote,
            branch: target.branch,
            target_ref: target.target_ref,
            previous_tip: target.ours,
            ours: target.ours,
            theirs: Some(remote_tip),
            ahead,
            behind,
            pulled: 0,
            pushed: 0,
            conflicts: 0,
            commits: push_commits,
            files_changed: push_files_changed,
            action: Some(action.to_owned()),
            integration: None,
        });
    }
    if action == "refuse" {
        return Err(RemoteSyncError::Failed(format!(
            "{}/{} has work the current stream does not have; run sd pull or sd sync first",
            target.remote, target.branch
        )));
    }
    if action != "up-to-date" {
        run_pre_push_guard(
            context,
            &target,
            &endpoint.url,
            Some(remote_tip),
            hook_journal,
        )?;
        let force = action == "force-with-lease";
        let lease = if let Some(expected) = options.expected_tip {
            Some(expected.oid())
        } else {
            force.then_some(remote_tip)
        };
        push_ref_checked(context, &target, endpoint, force, lease)?;
    }
    stream::record_published(
        context,
        timestamp,
        &target.remote,
        &target.branch,
        &target.ours.to_string(),
        options.target.as_deref(),
    )
    .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    Ok(Outcome {
        status: if action == "up-to-date" {
            "up-to-date".to_owned()
        } else {
            "published".to_owned()
        },
        stream: target.stream,
        remote: target.remote,
        branch: target.branch,
        target_ref: target.target_ref,
        previous_tip: target.ours,
        ours: target.ours,
        theirs: Some(remote_tip),
        ahead,
        behind,
        pulled: 0,
        pushed: if action == "up-to-date" { 0 } else { ahead },
        conflicts: 0,
        commits: if action == "up-to-date" {
            Vec::new()
        } else {
            push_commits
        },
        files_changed: if action == "up-to-date" {
            0
        } else {
            push_files_changed
        },
        action: Some(action.to_owned()),
        integration: None,
    })
}

pub(super) fn resolve_target(
    context: &WorkspaceContext,
    timestamp: &str,
    remote_override: Option<&str>,
    branch_override: Option<&str>,
    allow_branch_override: bool,
    restrict_named_target: bool,
) -> Result<StreamTarget, RemoteSyncError> {
    let binding = stream::current_binding(context, timestamp)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    resolve_target_with_binding(
        context,
        binding,
        remote_override,
        branch_override,
        allow_branch_override,
        restrict_named_target,
    )
}

pub(super) fn resolve_push_target(
    context: &WorkspaceContext,
    timestamp: &str,
    options: &PushOptions,
) -> Result<StreamTarget, RemoteSyncError> {
    let target = resolve_target(
        context,
        timestamp,
        options.remote.as_deref(),
        options.branch.as_deref(),
        options.branch.is_some(),
        false,
    )?;
    if let Some(value) = &options.expected_binding {
        let (expected_remote, expected_branch) =
            resolve_expected_binding(context, timestamp, value)?;
        if target.remote != expected_remote || target.branch != expected_branch {
            return Err(RemoteSyncError::Failed(format!(
                "push binding mismatch: expected {expected_remote}/{expected_branch}, actual {}/{}",
                target.remote, target.branch
            )));
        }
    }
    if target.stream == DEFAULT_STREAM && options.branch.is_some() {
        return Err(RemoteSyncError::Invalid(
            "'push <branch>' is only valid for a named stream".to_owned(),
        ));
    }
    if target.stream == DEFAULT_STREAM && options.target.is_some() {
        return Err(RemoteSyncError::Invalid(
            "'-t' is only valid for a named stream".to_owned(),
        ));
    }
    Ok(target)
}

pub(super) fn resolve_target_with_binding(
    context: &WorkspaceContext,
    binding: stream::StreamBinding,
    remote_override: Option<&str>,
    branch_override: Option<&str>,
    allow_branch_override: bool,
    restrict_named_target: bool,
) -> Result<StreamTarget, RemoteSyncError> {
    let info = context.repository.info();
    let source_ref = if binding.name == DEFAULT_STREAM {
        info.head_name.clone().ok_or_else(|| {
            RemoteSyncError::Failed("remote sync requires a branch checkout".to_owned())
        })?
    } else {
        format!("refs/sd/streams/{}", binding.name)
    };
    let ours = context.repository.head_commit().map_err(git_error)?;
    let default_branch = binding.default_branch.clone().or_else(|| {
        info.head_name
            .as_deref()
            .and_then(|name| name.strip_prefix("refs/heads/"))
            .map(str::to_owned)
    });
    let branch = if allow_branch_override {
        branch_override.map(str::to_owned)
    } else {
        None
    }
    .or(binding.remote_branch.clone())
    .or(default_branch)
    .ok_or_else(|| {
        RemoteSyncError::Failed(format!(
            "stream {} is not bound to a remote branch",
            binding.name
        ))
    })?;
    validate_branch(&branch)?;
    let remote = remote_override
        .map(str::to_owned)
        .or(binding.remote.clone())
        .unwrap_or_else(|| "origin".to_owned());
    let lease_allowed = binding.remote.as_deref() == Some(remote.as_str())
        && binding.remote_branch.as_deref() == Some(branch.as_str());
    if binding.name != DEFAULT_STREAM {
        if let (Some(bound), Some(explicit)) = (binding.remote.as_deref(), remote_override) {
            if bound != explicit {
                return Err(RemoteSyncError::Failed(format!(
                    "remote {explicit} is not authorized for stream {}; it is bound to {bound}",
                    binding.name
                )));
            }
        }
        if restrict_named_target {
            if let Some(explicit) = branch_override {
                let bound_branch = binding.remote_branch.as_deref();
                let target_branch = binding
                    .target_ref
                    .as_deref()
                    .and_then(|value| value.strip_prefix("refs/heads/"));
                if bound_branch != Some(explicit) && target_branch != Some(explicit) {
                    return Err(RemoteSyncError::Failed(format!(
                        "remote branch {explicit} is not authorized for stream {}; use its bound branch",
                        binding.name
                    )));
                }
            }
        }
    }
    Ok(StreamTarget {
        stream: binding.name,
        remote,
        branch,
        target_ref: source_ref.clone(),
        source_ref,
        ours,
        last_pushed_tip: binding
            .last_pushed_tip
            .as_deref()
            .and_then(|value| Oid::from_str(value).ok()),
        lease_allowed,
    })
}

pub(super) fn ensure_no_pending_merge(
    context: &WorkspaceContext,
    preview: bool,
) -> Result<(), RemoteSyncError> {
    if preview {
        return Ok(());
    }
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    if transaction_path.is_file() {
        return Err(RemoteSyncError::Failed(
            "a stream merge is in progress; finalize it before reconciling again".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
std::thread_local! {
    static FETCH_BRANCH_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_fetch_branch_calls() {
    FETCH_BRANCH_CALLS.with(|count| count.set(0));
}

#[cfg(test)]
pub(super) fn fetch_branch_calls() -> usize {
    FETCH_BRANCH_CALLS.with(std::cell::Cell::get)
}

pub(crate) fn fetch_branch(
    repository: &GitRepository,
    remote: &str,
    branch: &str,
) -> Result<Option<Oid>, RemoteSyncError> {
    #[cfg(test)]
    FETCH_BRANCH_CALLS.with(|count| count.set(count.get() + 1));
    repository
        .fetch_branch_tracking(remote, branch)
        .map_err(git_error)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn push_ref(
    context: &WorkspaceContext,
    target: &StreamTarget,
    force: bool,
    lease: Option<Oid>,
) -> Result<(), RemoteSyncError> {
    crate::config::require_push_allowed(&context.repository.info().common_git_dir)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    let endpoint = publication_endpoint(context, &target.remote, None)?;
    push_ref_checked(context, target, &endpoint, force, lease)
}

fn push_ref_checked(
    context: &WorkspaceContext,
    target: &StreamTarget,
    endpoint: &PublicationEndpoint,
    force: bool,
    lease: Option<Oid>,
) -> Result<(), RemoteSyncError> {
    crate::progress::phase("Pushing local changes");
    let prefix = if force { "+" } else { "" };
    let target_ref = format!("refs/heads/{}", target.branch);
    let refspec = format!("{prefix}{}:{target_ref}", target.source_ref);
    context
        .repository
        .push_remote_at(
            &target.remote,
            &[refspec.as_str()],
            &target_ref,
            target.ours,
            lease,
            Some(endpoint),
        )
        .map_err(git_error)
}

pub(super) fn run_pre_push_guard(
    context: &WorkspaceContext,
    target: &StreamTarget,
    remote_url: &str,
    remote_tip: Option<Oid>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(), RemoteSyncError> {
    crate::progress::phase("Running pre-push hooks");
    let result = crate::hook_protocol::run_guard_hook_result_for_repository(
        &context.repository,
        &context.repo_root,
        "pre-push",
        || -> Result<(Vec<std::ffi::OsString>, Vec<u8>), RemoteSyncError> {
            let remote_ref = format!("refs/heads/{}", target.branch);
            let old_oid = remote_tip
                .map(|oid| oid.to_string())
                .unwrap_or_else(|| "0".repeat(target.ours.to_string().len()));
            let stdin = format!(
                "{} {} {} {}\n",
                target.source_ref, target.ours, remote_ref, old_oid
            );
            Ok((
                vec![target.remote.clone().into(), remote_url.into()],
                stdin.into_bytes(),
            ))
        },
    )?;
    let Some(result) = result else {
        return Ok(());
    };
    hook_journal.push(result.journal_entry());
    if result.guard_succeeded() {
        Ok(())
    } else {
        Err(RemoteSyncError::Failed(
            crate::hook_protocol::format_hook_failure(&result),
        ))
    }
}

pub(super) fn update_target(
    context: &WorkspaceContext,
    timestamp: &str,
    target: &StreamTarget,
    new_tip: Oid,
) -> Result<(), RemoteSyncError> {
    crate::progress::phase("Updating worktree");
    if target.stream == DEFAULT_STREAM && !target.target_ref.starts_with("refs/heads/") {
        return Err(RemoteSyncError::Failed(
            "default stream target is not a local branch".to_owned(),
        ));
    }
    context
        .repository
        .checkout_reference_cas(
            &target.target_ref,
            target.ours,
            new_tip,
            target.stream == DEFAULT_STREAM,
        )
        .map_err(git_error)?;
    // WHY: Keep `.sd/streams.json` metadata tip aligned with `refs/sd/streams/<name>` after pull updates.
    if target.stream != DEFAULT_STREAM {
        stream::record_rebased_head(context, timestamp, &target.stream, target.ours, new_tip)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    }
    Ok(())
}

pub(super) fn merge_remote(
    context: &WorkspaceContext,
    timestamp: &str,
    target: &StreamTarget,
    theirs: Oid,
    (ahead, behind): (usize, usize),
    options: &PullOptions,
) -> Result<Outcome, RemoteSyncError> {
    crate::progress::phase("Merging remote changes");
    let base = context
        .repository
        .merge_base(target.ours, theirs)
        .map_err(git_error)?;
    let result = context
        .repository
        .merge_commits(base, target.ours, theirs)
        .map_err(git_error)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let remote_ref = format!("refs/remotes/{}/{}", target.remote, target.branch);
    if result.conflicts.is_empty() {
        context
            .repository
            .require_commit_allowed()
            .map_err(git_error)?;
        let signature = merge::configured_signature(context)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        let commit = context
            .repository
            .commit_object(
                result.partial_tree,
                &[target.ours, theirs],
                &format!("Merge {remote_ref}"),
                &signature,
                &signature,
            )
            .map_err(git_error)?;
        // Run checkout_reference_cas outside an outer index transaction so ref locking,
        // clean-worktree revalidation, index publication, and ref commit keep their
        // recoverable RepoRef -> GitIndex commit sequence.
        context
            .repository
            .checkout_reference_cas(
                &target.target_ref,
                target.ours,
                commit,
                target.stream == DEFAULT_STREAM,
            )
            .map_err(git_error)?;
        if target.stream != DEFAULT_STREAM {
            stream::record_rebased_head(context, timestamp, &target.stream, target.ours, commit)
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        }
        let _ = fs_remove(&transaction_path);
        let conflicts_path = paths.conflicts_path(&context.worktree);
        if conflicts_path.exists() {
            conflicts::write_conflict_store(&conflicts_path, Vec::new())
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        }
        let commits = incoming_commits(&context.repository, target.ours, theirs)?;
        let files_changed = context
            .repository
            .diff_commits(target.ours, commit)
            .map_err(git_error)?
            .len();
        return Ok(Outcome {
            status: "merged".to_owned(),
            stream: target.stream.clone(),
            remote: target.remote.clone(),
            branch: target.branch.clone(),
            target_ref: target.target_ref.clone(),
            previous_tip: target.ours,
            ours: commit,
            theirs: Some(theirs),
            ahead,
            behind,
            pulled: behind,
            pushed: 0,
            conflicts: 0,
            commits,
            files_changed,
            action: Some("merge".to_owned()),
            integration: None,
        });
    }

    context.repository.with_index_transaction(|| {
        context
            .repository
            .ensure_clean_worktree_for_checkout(theirs)
            .map_err(git_error)?;
        let transaction = MergeTransaction {
            version: 2,
            id: Uuid::new_v4().to_string(),
            origin: "remote-pull".to_owned(),
            current_commit: target.ours.to_string(),
            incoming_commit: theirs.to_string(),
            base: base.to_string(),
            partial_tree: result.partial_tree.to_string(),
            conflict_paths: result
                .conflicts
                .iter()
                .map(|conflict| conflict.path.clone())
                .collect(),
            resolution_paths: Vec::new(),
            target_ref: target.target_ref.clone(),
            source_stream: Some(remote_ref.clone()),
            touched_paths: result.touched_paths.clone(),
            created_at: timestamp.to_owned(),
            sidequest_name: None,
            publish_remote: options.sync.then(|| target.remote.clone()),
            replay: None,
        };
        let mut conflict_records = Vec::new();
        for conflict in &result.conflicts {
            let triple_hash = crate::resolution_cache::triple_hash(
                conflict.base.bytes.as_deref(),
                conflict.ours.bytes.as_deref(),
                conflict.theirs.bytes.as_deref(),
                conflict.base.mode,
                conflict.ours.mode,
                conflict.theirs.mode,
            );
            conflict_records.push(
                merge::conflict_record(
                    conflict,
                    SideRef {
                        r#ref: target.target_ref.clone(),
                        name: target.stream.clone(),
                        kind: if target.stream == DEFAULT_STREAM {
                            "branch".to_owned()
                        } else {
                            "stream".to_owned()
                        },
                        location: "local".to_owned(),
                        current: true,
                        commit: target.ours.to_string(),
                        extra: std::collections::BTreeMap::new(),
                    },
                    SideRef {
                        r#ref: remote_ref.clone(),
                        name: remote_ref.clone(),
                        kind: "remote-branch".to_owned(),
                        location: "remote".to_owned(),
                        current: false,
                        commit: theirs.to_string(),
                        extra: std::collections::BTreeMap::new(),
                    },
                    triple_hash,
                    "pull",
                    timestamp,
                )
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))?,
            );
        }
        conflicts::write_conflict_store(&paths.conflicts_path(&context.worktree), conflict_records)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        sidecar::write_json_atomic(&transaction_path, &transaction)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        for write in &result.writes {
            merge::materialize_write(
                &context.repo_root,
                &write.path,
                write.bytes.as_deref(),
                write.mode,
            )
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        }
        for conflict in &result.conflicts {
            merge::materialize_write(
                &context.repo_root,
                &conflict.path,
                Some(&conflict.marker_bytes),
                conflict.ours.mode.or(conflict.theirs.mode),
            )
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        }
        let conflict_path = paths.conflicts_path(&context.worktree);
        let (mut stored, existed) = conflicts::read_conflict_store(&conflict_path)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        if existed {
            for record in &mut stored.conflicts {
                record.view_flushed = Some(true);
            }
            conflicts::write_conflict_store(&conflict_path, stored.conflicts)
                .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
        }
        Ok(Outcome {
            status: "conflicted".to_owned(),
            stream: target.stream.clone(),
            remote: target.remote.clone(),
            branch: target.branch.clone(),
            target_ref: target.target_ref.clone(),
            previous_tip: target.ours,
            ours: target.ours,
            theirs: Some(theirs),
            ahead,
            behind,
            pulled: 0,
            pushed: 0,
            conflicts: result.conflicts.len(),
            commits: Vec::new(),
            files_changed: 0,
            action: Some("merge".to_owned()),
            integration: None,
        })
    })
}

pub(crate) fn commit_count_from_root(
    context: &WorkspaceContext,
    ours: Oid,
) -> Result<usize, RemoteSyncError> {
    let Some(first) = context.repository.first_commit().map_err(git_error)? else {
        return Ok(1);
    };
    context
        .repository
        .rev_list_count(first, ours)
        .map(|count| count + 1)
        .map_err(git_error)
}

pub(super) fn refuse_dirty_worktree(context: &WorkspaceContext) -> Result<(), RemoteSyncError> {
    let (phantom_repair, precomputed_status) =
        crate::reconcile::repair_phantom_dirty_paths_and_status(&context.repository)
            .map_err(|error| RemoteSyncError::Failed(error.to_string()))?;
    if !phantom_repair.unresolved.is_empty() {
        let unresolved = phantom_repair
            .unresolved
            .iter()
            .map(|failure| format!("{} ({})", failure.path, failure.error))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(RemoteSyncError::Failed(format!(
            "Git index metadata could not be refreshed for {unresolved}; run `sd doctor fix`"
        )));
    }
    let worktree_entries = match precomputed_status {
        Some(entries) => entries,
        None => {
            let refreshed_repository = if phantom_repair.healed.is_empty() {
                None
            } else {
                Some(
                    GitRepository::discover(&context.repo_root)
                        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?,
                )
            };
            let repository = refreshed_repository.as_ref().unwrap_or(&context.repository);
            repository.worktree_status().map_err(git_error)?
        }
    };
    // WHY: The incoming commit is not known before the fetch. The checkout checks nested
    // repositories against it.
    let dirty = context
        .repository
        .blocking_paths(worktree_entries, None)
        .map_err(git_error)?;
    if dirty.is_empty() {
        Ok(())
    } else {
        Err(RemoteSyncError::Failed(format!(
            "opened or modified files block remote synchronization: {}",
            dirty.join(", ")
        )))
    }
}

pub(super) fn validate_remote(
    context: &WorkspaceContext,
    remote: &str,
) -> Result<(), RemoteSyncError> {
    if context.repository.has_remote(remote).map_err(git_error)? {
        Ok(())
    } else {
        Err(RemoteSyncError::Failed(format!(
            "no remote '{remote}' configured"
        )))
    }
}

pub(super) fn validate_branch(branch: &str) -> Result<(), RemoteSyncError> {
    if branch.trim().is_empty() || branch.starts_with('-') {
        return Err(RemoteSyncError::Invalid(
            "remote branch must not be empty".to_owned(),
        ));
    }
    if !Reference::is_valid_name(&format!("refs/heads/{branch}")) {
        return Err(RemoteSyncError::Invalid(format!(
            "invalid remote branch '{branch}'"
        )));
    }
    Ok(())
}

pub(crate) fn parse_expected_source(value: &str) -> Result<Oid, String> {
    Oid::from_str(value)
        .ok()
        .filter(|oid| value.len() == 40 && *oid != Oid::ZERO_SHA1)
        .ok_or_else(|| "-s requires a nonzero 40-character hex source HEAD".to_owned())
}

pub(crate) fn parse_expected_endpoint(value: &str) -> Result<String, String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(
            "-E requires the 64-character hex pushEndpointId from live inspection".to_owned(),
        );
    }
    Ok(value.to_ascii_lowercase())
}

fn check_source(expected: Option<Oid>, actual: Oid) -> Result<(), RemoteSyncError> {
    if let Some(expected) = expected {
        if expected != actual {
            return Err(RemoteSyncError::Failed(format!(
                "source HEAD mismatch: expected {expected}, actual {actual}"
            )));
        }
    }
    Ok(())
}

pub(super) fn parse_expected_tip_value(value: &str) -> Result<ExpectedTip, RemoteSyncError> {
    if value.is_empty() {
        return Err(RemoteSyncError::Invalid(
            "-e requires a valid 40-character hex OID or 'none'".to_owned(),
        ));
    }
    if value == "none" {
        return Ok(ExpectedTip::Absent);
    }
    if value.len() != 40 || !value.chars().all(|character| character.is_ascii_hexdigit()) {
        return Err(RemoteSyncError::Invalid(
            "-e requires a valid 40-character hex OID or 'none'".to_owned(),
        ));
    }
    let oid = Oid::from_str(value).map_err(|_| {
        RemoteSyncError::Invalid("-e requires a valid 40-character hex OID or 'none'".to_owned())
    })?;
    if oid == Oid::ZERO_SHA1 {
        Ok(ExpectedTip::Absent)
    } else {
        Ok(ExpectedTip::Commit(oid))
    }
}

/// Reads `-b` as `<remote>/<branch>` or `<branch>`.
///
/// A branch name can contain `/`, so the text before the first `/` is a remote only if that remote
/// is configured. A plain branch uses the remote that the stream is bound to. Publication relies on
/// this value as a guard, so an unbound stream is refused and no destination is inferred.
pub(super) fn resolve_expected_binding(
    context: &WorkspaceContext,
    timestamp: &str,
    value: &str,
) -> Result<(String, String), RemoteSyncError> {
    if let Some((remote, branch)) = value.split_once('/') {
        if context.repository.has_remote(remote).map_err(git_error)? {
            validate_branch(branch)?;
            return Ok((remote.to_owned(), branch.to_owned()));
        }
    }
    validate_branch(value)?;
    let remote = stream::read_binding(context, timestamp, false)
        .map_err(|error| RemoteSyncError::Failed(error.to_string()))?
        .remote
        .filter(|remote| !remote.is_empty())
        .ok_or_else(|| {
            RemoteSyncError::Publication(
                "unbound",
                format!("-b {value} needs a bound remote; use -b <remote>/{value}"),
            )
        })?;
    Ok((remote, value.to_owned()))
}

pub(crate) fn validate_push_preconditions(
    context: &WorkspaceContext,
    timestamp: &str,
    expected_binding: Option<&str>,
    expected_tip: Option<&str>,
    expected_source: Option<Option<Oid>>,
    expected_endpoint: Option<&str>,
    bound_only: bool,
) -> Result<(PrefetchedRemoteTip, Option<Oid>, Option<String>), RemoteSyncError> {
    let expected_tip = expected_tip.map(parse_expected_tip_value).transpose()?;
    let expected_binding = expected_binding
        .map(|value| resolve_expected_binding(context, timestamp, value))
        .transpose()?;
    let target = if bound_only {
        bound_target(context, timestamp, None)?
    } else {
        resolve_target(context, timestamp, None, None, false, false)?.into()
    };
    if target.head.is_none() && expected_source != Some(None) {
        return Err(RemoteSyncError::Publication(
            "unborn",
            "unborn HEAD requires -s none -e none".to_owned(),
        ));
    }
    if expected_source.is_some_and(|source| source != target.head) {
        return Err(RemoteSyncError::Publication(
            "refused",
            "source HEAD mismatch".to_owned(),
        ));
    }
    if let Some((expected_remote, expected_branch)) = expected_binding {
        if target.remote != expected_remote || target.branch != expected_branch {
            return Err(RemoteSyncError::Publication(
                "refused",
                format!(
                    "push binding mismatch: expected {expected_remote}/{expected_branch}, actual {}/{}",
                    target.remote, target.branch
                ),
            ));
        }
    }
    let endpoint = publication_endpoint(context, &target.remote, expected_endpoint)?;
    let remote_tip = inspect_publication(context, &target.remote, &target.branch, &endpoint)?;
    if let Some(expected) = expected_tip {
        match (expected, remote_tip) {
            (ExpectedTip::Absent, Some(actual)) => {
                return Err(RemoteSyncError::Publication(
                    "refused",
                    format!(
                        "push lease mismatch: expected an absent remote tip, actual {}/{} tip {}",
                        target.remote, target.branch, actual
                    ),
                ));
            }
            (ExpectedTip::Commit(expected_oid), None) => {
                return Err(RemoteSyncError::Publication(
                    "refused",
                    format!(
                        "push lease mismatch: expected an existing remote tip {}, but {}/{} is absent",
                        expected_oid, target.remote, target.branch
                    ),
                ));
            }
            (ExpectedTip::Commit(expected_oid), Some(actual)) if expected_oid != actual => {
                return Err(RemoteSyncError::Publication(
                    "refused",
                    format!(
                        "push lease mismatch: expected {}, actual {}/{} tip {}",
                        expected_oid, target.remote, target.branch, actual
                    ),
                ));
            }
            _ => {}
        }
    }
    Ok((
        PrefetchedRemoteTip {
            remote: target.remote,
            branch: target.branch,
            tip: remote_tip,
            // Resolve the binding again after submit hooks before reusing the tip.
            binding: None,
            endpoint: endpoint.url,
            publication: true,
        },
        target.head,
        endpoint.id,
    ))
}

pub(super) fn parse_pull(args: &[String]) -> Result<PullOptions, RemoteSyncError> {
    let mut options = PullOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-R" => {
                index += 1;
                options.remote = Some(
                    args.get(index)
                        .ok_or_else(|| missing_value("-R"))?
                        .to_owned(),
                );
            }
            "-n" => options.preview = true,
            "-f" => options.force = true,
            "-e" => options.fetch_only = true,
            "-M" => {
                index += 1;
                options.mode = Some(parse_mode(args.get(index))?);
            }
            value if value.starts_with('-') => return Err(unknown_option(value)),
            value => {
                if options.branch.replace(value.to_owned()).is_some() {
                    return Err(RemoteSyncError::Invalid(
                        "pull accepts at most one branch argument".to_owned(),
                    ));
                }
            }
        }
        index += 1;
    }
    Ok(options)
}

pub(super) fn parse_push(args: &[String]) -> Result<PushOptions, RemoteSyncError> {
    let mut options = PushOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-R" => {
                index += 1;
                options.remote = Some(
                    args.get(index)
                        .ok_or_else(|| missing_value("-R"))?
                        .to_owned(),
                );
            }
            "-e" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("-e"))?.as_str();
                options.expected_tip = Some(parse_expected_tip_value(value)?);
            }
            "-E" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("-E"))?;
                options.expected_endpoint =
                    Some(parse_expected_endpoint(value).map_err(RemoteSyncError::Invalid)?);
            }
            "-s" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("-s"))?;
                options.expected_source =
                    Some(parse_expected_source(value).map_err(RemoteSyncError::Invalid)?);
            }
            "-b" => {
                index += 1;
                let binding = args.get(index).ok_or_else(|| missing_value("-b"))?;
                options.expected_binding = Some(binding.to_owned());
            }
            "-n" => options.preview = true,
            "-t" => {
                index += 1;
                options.target = Some(
                    args.get(index)
                        .ok_or_else(|| missing_value("-t"))?
                        .to_owned(),
                );
            }
            "-f" => options.force = true,
            value if value.starts_with('-') => return Err(unknown_option(value)),
            value => {
                if options.branch.replace(value.to_owned()).is_some() {
                    return Err(RemoteSyncError::Invalid(
                        "push accepts at most one branch argument".to_owned(),
                    ));
                }
            }
        }
        index += 1;
    }
    Ok(options)
}

pub(super) fn parse_sync(args: &[String]) -> Result<SyncOptions, RemoteSyncError> {
    let mut options = SyncOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-R" => {
                index += 1;
                options.remote = Some(
                    args.get(index)
                        .ok_or_else(|| missing_value("-R"))?
                        .to_owned(),
                );
            }
            "-n" => options.preview = true,
            "-f" => options.force = true,
            "-M" => {
                index += 1;
                options.mode = Some(parse_mode(args.get(index))?);
            }
            value if value.starts_with('-') => return Err(unknown_option(value)),
            _ => {
                return Err(RemoteSyncError::Invalid(
                    "sync takes no file or revision arguments".to_owned(),
                ))
            }
        }
        index += 1;
    }
    Ok(options)
}

fn parse_mode(value: Option<&String>) -> Result<IntegrationMode, RemoteSyncError> {
    let value = value.ok_or_else(|| missing_value("-M"))?;
    IntegrationMode::parse(value)
        .map_err(|message| RemoteSyncError::Invalid(format!("-M {message}")))
}

pub(super) fn missing_value(flag: &str) -> RemoteSyncError {
    RemoteSyncError::Invalid(format!("{flag} requires a value"))
}

pub(super) fn unknown_option(option: &str) -> RemoteSyncError {
    RemoteSyncError::Invalid(format!("unknown option '{option}'"))
}

pub(super) fn git_error(error: GitRepositoryError) -> RemoteSyncError {
    RemoteSyncError::Failed(error.to_string())
}

pub(super) fn fs_remove(path: &PathBuf) -> Result<(), RemoteSyncError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RemoteSyncError::Failed(format!(
            "could not remove recovery marker {}: {error}",
            path.display()
        ))),
    }
}

pub(super) fn timestamp_now() -> Result<String, RemoteSyncError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .map_err(|_| RemoteSyncError::Failed("system clock is before Unix epoch".to_owned()))
}
