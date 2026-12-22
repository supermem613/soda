use super::*;
use crate::git_engine::reserved_soda_path;

pub(super) fn finish(
    repository: &GitRepository,
    entry: &SidequestEntry,
    options: &FinishOptions,
    fold: Oid,
    home_dir: &Path,
) -> Result<Value, SidequestFoldError> {
    let parents = repository.commit_parents(fold)?;
    let commit = repository
        .list_commits(Some(fold), 1)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("existing fold commit is unavailable"))?;
    let named_fold = commit.summary == format!("Fold sidequest {}", entry.name)
        || commit
            .message
            .lines()
            .any(|line| line == format!("Sidequest-Name: {}", entry.name));
    if parents.len() != 2 || parents[0].to_string() != entry.base_sha || !named_fold {
        return Err(invalid(
            "supplied commit is not the recorded sidequest's existing fold",
        ));
    }
    let current = reference_target(repository, &entry.origin_ref)?;
    let already_cleaned = is_cleanup_commit(repository, current, fold, &entry.name)?;
    if current != fold && !already_cleaned {
        return Err(invalid(
            "origin no longer points to the supplied fold or its metadata cleanup commit",
        ));
    }
    let reserved = repository.reserved_soda_paths_at(fold)?;
    if reserved.is_empty() {
        return Err(invalid(
            "the supplied fold does not track reserved Soda metadata",
        ));
    }
    if entry.state == "finished" {
        if entry.merged_commit.as_deref() != Some(current.to_string().as_str()) || !already_cleaned
        {
            return Err(invalid(
                "stored finish receipt does not match the origin cleanup commit",
            ));
        }
        return receipt(entry, fold, current, "pruned", None);
    }
    let stream_ref = stream_reference(&entry.stream);
    match reference_target(repository, &stream_ref) {
        Ok(tip) if tip == parents[1] => {}
        Err(SidequestFoldError::Git(error)) if already_cleaned && error.is_missing_reference() => {}
        _ => {
            return Err(invalid(
                "sidequest stream no longer matches the existing fold",
            ))
        }
    }
    let sidequest_path = Path::new(&entry.path);
    let sidequest_exists = path_exists(sidequest_path)?;
    if sidequest_exists {
        ensure_clean(&GitRepository::discover(sidequest_path)?, &entry.name)?;
    }
    let paths = repository.partial_finish_paths(parents[0], fold)?;
    if options.dry_run {
        return Ok(json!({
            "status": "planned", "name": entry.name, "recoveredFold": fold.to_string(),
            "reservedPaths": reserved, "checkoutPaths": paths, "preserveLiveMetadata": true,
            "current": current.to_string(), "alreadyCleaned": already_cleaned,
        }));
    }
    if sidequest_exists {
        finish_check_boundary(
            Path::new(&entry.repo_root),
            home_dir,
            sidequest_path,
            &entry.name,
            &entry.stream,
            false,
        )?;
    }
    let inspection = crate::interlock::inspect_git_interlock_for_repository(repository)
        .map_err(|error| invalid(&format!("could not verify origin interlock: {error}")))?;
    if !inspection.healthy || !inspection.is_managed {
        return Err(invalid(
            "repair the origin Git interlock with sd hooks rebind before finish recovery",
        ));
    }
    let cleanup = if already_cleaned {
        current
    } else {
        let tree = repository.tree_without_reserved_soda_metadata(fold)?;
        let signature = current_signature(
            home_dir,
            Path::new(&entry.repo_root),
            Path::new(&entry.repo_root),
        )?;
        repository.commit_object(
            tree,
            &[fold],
            &cleanup_message(&entry.name, fold),
            &signature,
            &signature,
        )?
    };
    let backup = repository.recover_partial_finish_checkout(
        &entry.origin_ref,
        current,
        cleanup,
        parents[0],
        fold,
    )?;
    let cleanup_status = prune_sidequest(PruneSidequestInput {
        repository,
        stream_ref: &stream_ref,
        stream_tip: parents[1],
        sidequest_exists,
        sidequest_path,
        home_dir,
        entry,
        merged_commit: cleanup.to_string(),
        from_inside: false,
        retain_receipt: true,
    })?;
    receipt(entry, fold, cleanup, cleanup_status, Some(&backup))
}

fn is_cleanup_commit(
    repository: &GitRepository,
    current: Oid,
    fold: Oid,
    name: &str,
) -> Result<bool, SidequestFoldError> {
    if repository.commit_parents(current)? != [fold]
        || repository.commit_subject(current)? != cleanup_message(name, fold)
    {
        return Ok(false);
    }
    let changes = repository.diff_commits(fold, current)?;
    Ok(!changes.is_empty()
        && changes.iter().all(|change| {
            change.status == git2::Delta::Deleted
                && change.old_path.as_deref().is_some_and(reserved_soda_path)
        })
        && repository.reserved_soda_paths_at(current)?.is_empty())
}

fn cleanup_message(name: &str, fold: Oid) -> String {
    format!("Recover sidequest {name} after fold {fold}")
}

fn receipt(
    entry: &SidequestEntry,
    fold: Oid,
    cleanup: Oid,
    status: &str,
    backup: Option<&Path>,
) -> Result<Value, SidequestFoldError> {
    let mut result = finish_receipt(&entry.name, cleanup, &[fold], status, None);
    result["recoveredFold"] = json!(fold.to_string());
    result["recoveryBackup"] = json!(backup.map(|path| path.to_string_lossy()));
    Ok(result)
}

fn invalid(message: &str) -> SidequestFoldError {
    SidequestFoldError::InvalidInput(message.to_owned())
}
