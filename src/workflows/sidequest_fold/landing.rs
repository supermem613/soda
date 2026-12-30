use super::*;
use crate::sidequest_registry::{
    try_mutate_global_sidequests, LandingPhase, LandingReceipt, SidequestMutateError,
};

fn invalid(message: impl fmt::Display) -> SidequestFoldError {
    SidequestFoldError::InvalidInput(message.to_string())
}

fn save(
    home: &Path,
    entry: &SidequestEntry,
    landing: Option<&LandingReceipt>,
) -> Result<(), SidequestFoldError> {
    try_mutate_global_sidequests(home, |registry| {
        let current = registry
            .sidequests
            .get_mut(&entry.name)
            .filter(|row| {
                row.same_instance(entry)
                    && row.state == entry.state
                    && row.base_sha == entry.base_sha
                    && row.landing == entry.landing
            })
            .ok_or_else(|| invalid("sidequest changed during finish"))?;
        current.landing = landing.cloned();
        if landing.is_some_and(|receipt| receipt.phase == LandingPhase::Landed) {
            current.metadata = None;
        }
        Ok(())
    })
    .map_err(|error| match error {
        SidequestMutateError::Store(error) => error.into(),
        SidequestMutateError::Rejected(error) => error,
    })
}

fn result(entry: &SidequestEntry, receipt: &LandingReceipt, cleanup: &str) -> Value {
    json!({
        "status":"finished", "name":entry.name, "integrationMode":entry.mode(),
        "finishMode":receipt.finish_mode,"commit":receipt.after, "cleanup":cleanup, "finishCheck":{"bypassed":receipt.bypassed},
        "receipt":receipt.review()
    })
}

pub(super) fn finish(
    entry: &SidequestEntry,
    options: &FinishOptions,
    home: &Path,
    origin: &Path,
    repo: GitRepository,
    inside: bool,
) -> Result<Value, SidequestFoldError> {
    let name = &entry.name;
    let stream_ref = stream_reference(&entry.stream);
    let before = parse_commit(&entry.base_sha, "baseSha")?;
    let entry_id = entry
        .entry_id
        .as_deref()
        .ok_or_else(|| invalid("missing sidequest instance"))?;
    let current = reference_target(&repo, &entry.origin_ref)?;
    check_origin(entry, &repo, current)?;
    if let Some(receipt) = &entry.landing {
        if receipt.entry_id != entry_id || receipt.before != entry.base_sha {
            return Err(invalid(
                "finish receipt does not match this sidequest instance",
            ));
        }
        if inside {
            return Err(invalid(
                "retry interrupted finish from the recorded origin worktree",
            ));
        }
        return resume(entry, receipt, options, home, origin, &repo, current);
    }

    let mode = options
        .finish_mode
        .or(entry.finish_mode)
        .unwrap_or_default();
    if mode == FinishMode::Preserve && options.description.is_some() {
        return Err(invalid(
            "rebase finish -d requires squash; preserve keeps the original messages",
        ));
    }
    let tip = reference_target(&repo, &stream_ref)?;
    let (child, count) = validate_source(entry, &repo, before, tip)?;
    let message = if mode == FinishMode::Squash && before != tip {
        if repo.commit_tree_id(tip)? == repo.commit_tree_id(before)? {
            return Err(invalid(
                "sidequest changes cancel out; use -F preserve to keep the commits",
            ));
        }
        Some(
            options
                .description
                .clone()
                .unwrap_or_else(|| format!("Finish sidequest {name}")),
        )
    } else {
        None
    };
    if options.dry_run {
        let mut plan = preview_finish(entry, origin, home)?;
        plan["finishMode"] = json!(mode);
        plan["commitCount"] = json!(count);
        plan["landingCommitCount"] = json!(if message.is_some() { 1 } else { count });
        plan["subject"] = match &message {
            Some(text) => json!(squash_subject(text)),
            None if before != tip => json!(repo.commit_subject(tip)?),
            None => Value::Null,
        };
        if plan["stale"] == false {
            let mut next = format!("sd sidequest finish {name}");
            if options.finish_mode.is_some() {
                next.push_str(" -F ");
                next.push_str(mode.as_str());
            }
            if options.description.is_some() {
                next.push_str(" -d <text>");
            }
            plan["next"] = json!([next]);
        }
        return Ok(plan);
    }
    if current != before {
        return Err(invalid(format!(
            "sidequest {name} must be refreshed before it can be finished"
        )));
    }
    check_clean_origin(origin, &repo)?;
    let bypass = finish_check_boundary(
        Path::new(&entry.repo_root),
        home,
        Path::new(&entry.path),
        name,
        &entry.stream,
        options.force,
    )?;
    crate::merge::rebase::preflight(&child, entry, tip)?;
    check_clean_origin(origin, &repo)?;
    drop(child);
    check_checkout(&repo, before, tip)?;
    restore_origin_git_interlock(origin, &repo)?;
    let after = if let Some(message) = message {
        let signature = current_signature(home, Path::new(&entry.repo_root), origin)?;
        repo.commit_object(
            repo.commit_tree_id(tip)?,
            &[before],
            &message,
            &signature,
            &signature,
        )?
    } else {
        tip
    };
    record_finish_bypass(home, entry, bypass.as_deref())?;
    let receipt = LandingReceipt {
        entry_id: entry_id.to_owned(),
        before: before.to_string(),
        after: after.to_string(),
        child_tip: Some(tip.to_string()),
        finish_mode: mode,
        phase: LandingPhase::Prepared,
        bypassed: bypass.is_some(),
    };
    save(home, entry, Some(&receipt))?;
    let mut prepared = entry.clone();
    prepared.landing = Some(receipt.clone());
    if let Err(error) =
        repo.checkout_sidequest_cas(&entry.origin_ref, before, &stream_ref, tip, after)
    {
        // A rejected lease must not strand an unlanded child that now needs refresh.
        if before == after || reference_target(&repo, &entry.origin_ref)? != after {
            save(home, &prepared, None)?;
        }
        return Err(error.into());
    }
    cleanup(&prepared, receipt, &repo, home, inside)
}

// Match the Git summary without creating a commit during preview. A line
// break folds to one space, but spacing within each line stays intact.
fn squash_subject(message: &str) -> String {
    let mut lines = message.trim_start_matches('\n').lines();
    let mut subject = lines.next().unwrap_or_default().trim_ascii_end().to_owned();
    for line in lines
        .map(str::trim_ascii)
        .take_while(|line| !line.is_empty())
    {
        subject.push(' ');
        subject.push_str(line);
    }
    subject
}

fn resume(
    entry: &SidequestEntry,
    receipt: &LandingReceipt,
    options: &FinishOptions,
    home: &Path,
    origin: &Path,
    repo: &GitRepository,
    current: Oid,
) -> Result<Value, SidequestFoldError> {
    let before = parse_commit(&receipt.before, "recorded base")?;
    let after = parse_commit(&receipt.after, "landing tip")?;
    let tip = parse_commit(receipt.source_tip(), "recorded child tip")?;
    let message_changed = match &options.description {
        None => false,
        Some(text) => {
            receipt.finish_mode != FinishMode::Squash
                || before == after
                || repo.replay_source(after)?.message != *text
        }
    };
    if message_changed
        || options
            .finish_mode
            .is_some_and(|mode| mode != receipt.finish_mode)
    {
        return Err(invalid(
            "finish is already recorded; retry without -F or -d",
        ));
    }
    if options.dry_run {
        let mut plan = json!({
            "status":"planned", "name":entry.name, "integrationMode":entry.mode(),
            "finishMode":receipt.finish_mode, "receipt":receipt.review()
        });
        if receipt.phase == LandingPhase::Prepared {
            plan["commitCount"] = json!(repo.commit_range(before, tip)?.len());
            plan["landingCommitCount"] = json!(repo.commit_range(before, after)?.len());
            if before != after {
                plan["subject"] = json!(repo.commit_subject(after)?);
            }
        }
        return Ok(plan);
    }
    if receipt.phase == LandingPhase::Pruned {
        return Ok(result(entry, receipt, "pruned"));
    }
    let matches = match receipt.finish_mode {
        FinishMode::Preserve => after == tip,
        FinishMode::Squash if before == tip => after == before,
        FinishMode::Squash => {
            let tree = repo.commit_tree_id(after)?;
            repo.commit_parents(after)? == [before]
                && tree == repo.commit_tree_id(tip)?
                && tree != repo.commit_tree_id(before)?
        }
    };
    if !matches || !repo.is_ancestor(before, tip)? {
        return Err(invalid("recorded landing does not match the sidequest"));
    }
    // Equal tips cannot prove that the guarded checkout ran for a no-op.
    if receipt.phase == LandingPhase::Prepared && current == before {
        let mut active = entry.clone();
        active.landing = None;
        validate_source(&active, repo, before, tip)?;
        check_clean_origin(origin, repo)?;
        check_checkout(repo, before, after)?;
        restore_origin_git_interlock(origin, repo)?;
        repo.checkout_sidequest_cas(
            &entry.origin_ref,
            before,
            &stream_reference(&entry.stream),
            tip,
            after,
        )?;
    } else if current != after {
        return Err(invalid("cannot prove interrupted finish; origin changed"));
    }
    cleanup(entry, receipt.clone(), repo, home, false)
}

fn validate_source(
    entry: &SidequestEntry,
    repo: &GitRepository,
    before: Oid,
    tip: Oid,
) -> Result<(crate::workspace_init::WorkspaceContext, usize), SidequestFoldError> {
    let child = crate::workspace_init::review_workspace(Path::new(&entry.path)).map_err(invalid)?;
    crate::merge::rebase::preflight(&child, entry, tip)?;
    if child.repository.info().common_git_dir != repo.info().common_git_dir {
        return Err(invalid("sidequest does not belong to the recorded origin"));
    }
    if !repo.is_ancestor(before, tip)? {
        return Err(invalid(
            "sidequest is not a fast-forward of its recorded base",
        ));
    }
    let count = crate::merge::rebase::sources(repo, before, tip)?.len();
    if let Some(path) = repo.reserved_soda_paths_at(tip)?.first() {
        return Err(invalid(format!(
            "reserved Soda metadata path '{path}' is tracked"
        )));
    }
    Ok((child, count))
}

fn check_checkout(
    repo: &GitRepository,
    before: Oid,
    target: Oid,
) -> Result<(), SidequestFoldError> {
    if before != target {
        repo.require_commit_allowed()?;
        repo.ensure_clean_worktree_for_checkout(target)?;
        repo.check_ignored_checkout_collisions(target)?;
    }
    Ok(())
}

fn check_clean_origin(origin: &Path, repo: &GitRepository) -> Result<(), SidequestFoldError> {
    let context = crate::workspace_init::review_workspace(origin).map_err(invalid)?;
    crate::merge::assert_no_active_merge(&context)?;
    let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
    let pending = context.store.read("finish").map_err(invalid)?;
    if paths
        .unsubmit_transaction_path(&context.worktree)
        .try_exists()
        .map_err(invalid)?
        || pending.changelists.values().any(|cl| !cl.files.is_empty())
        || !repo.changes_blocking_update(None)?.is_empty()
    {
        return Err(invalid(
            "the origin worktree has uncommitted changes or a pending transaction",
        ));
    }
    Ok(())
}

fn cleanup(
    entry: &SidequestEntry,
    mut receipt: LandingReceipt,
    repo: &GitRepository,
    home: &Path,
    inside: bool,
) -> Result<Value, SidequestFoldError> {
    let before = parse_commit(&receipt.before, "origin before finish")?;
    let after = parse_commit(&receipt.after, "origin after finish")?;
    let tip = parse_commit(receipt.source_tip(), "child tip")?;
    if repo.head_commit()? != after || reference_target(repo, &entry.origin_ref)? != after {
        return Err(invalid("cannot verify landed fast-forward; child retained"));
    }
    if receipt.phase == LandingPhase::Prepared {
        if entry.origin_ref.starts_with("refs/sd/streams/") {
            let context = crate::workspace_init::cli_workspace_for_transaction_recovery(
                Path::new(&entry.repo_root),
                entry.created_at.clone(),
            )
            .map_err(invalid)?;
            crate::stream::record_rebased_head(
                &context,
                &entry.created_at,
                &entry.origin_stream,
                before,
                after,
            )?;
        }
        receipt.mark_landed();
        save(home, entry, Some(&receipt))?;
    }
    let current = read_global_sidequests(home)?
        .sidequests
        .remove(&entry.name)
        .filter(|row| row.same_instance(entry) && row.landing.as_ref() == Some(&receipt))
        .ok_or_else(|| invalid("sidequest changed after landing; refusing cleanup"))?;
    let path = Path::new(&entry.path);
    let exists = path_exists(path)?;
    let stream_ref = stream_reference(&entry.stream);
    if exists {
        let child = GitRepository::discover(path)?;
        if !repository_matches_path(&child, path)
            || child.info().common_git_dir != repo.info().common_git_dir
            || native_worktree_name(&child)? != entry.wt_name
            || child.head_commit()? != tip
            || !child.info().detached
        {
            return Err(invalid(
                "landed sidequest checkout changed; refusing cleanup",
            ));
        }
        // Pruning removes the leased stream before hollowing the child. A
        // crash can leave only .git before the orphan state is recorded.
        let husk = repo
            .resolve_reference(&stream_ref)
            .is_err_and(|error| error.is_missing_reference())
            && crate::sidequest_lifecycle::is_finish_husk(&current, path);
        if !husk {
            ensure_clean(&child, &entry.name)?;
        }
    }
    let status = prune_sidequest(PruneSidequestInput {
        repository: repo,
        stream_ref: &stream_ref,
        stream_tip: tip,
        sidequest_exists: exists,
        sidequest_path: path,
        home_dir: home,
        entry: &current,
        merged_commit: receipt.after.clone(),
        from_inside: inside,
        retain_receipt: true,
    })?;
    if status == "pruned" {
        receipt.mark_pruned();
    }
    Ok(result(entry, &receipt, status))
}
