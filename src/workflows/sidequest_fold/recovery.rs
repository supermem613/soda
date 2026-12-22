use super::*;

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
    if repository.head_commit()? != current {
        return Err(invalid("HEAD does not match the recorded origin ref"));
    }
    let folded_tip = parents[1];
    let stream_ref = stream_reference(&entry.stream);
    let stream_tip = match reference_target(repository, &stream_ref) {
        Ok(tip) => Some(tip),
        Err(SidequestFoldError::Git(error)) if error.is_missing_reference() => None,
        Err(error) => return Err(error),
    };
    let already_cleaned = current != fold;
    let recovered_tip = if already_cleaned {
        let current_parents = repository.commit_parents(current)?;
        match current_parents.as_slice() {
            [parent] if *parent == fold => folded_tip,
            [parent, tip] if *parent == fold && *tip != folded_tip => *tip,
            _ => return Err(invalid(not_cleanup_commit())),
        }
    } else {
        stream_tip.ok_or_else(|| invalid("sidequest stream is missing before finish recovery"))?
    };
    if !repository.is_ancestor(folded_tip, recovered_tip)? {
        return Err(invalid(
            "sidequest tip does not descend from the existing fold's sidequest parent",
        ));
    }
    if stream_tip.is_some_and(|tip| tip != recovered_tip) {
        return Err(invalid(
            "sidequest stream changed after publishing finish recovery",
        ));
    }
    let reserved = repository.reserved_soda_paths_at(fold)?;
    if reserved.is_empty() {
        return Err(invalid(
            "the supplied fold does not track reserved Soda metadata",
        ));
    }
    let plan =
        repository.plan_partial_finish_checkout(parents[0], fold, folded_tip, recovered_tip)?;
    if already_cleaned
        && (repository.commit_subject(current)? != cleanup_message(&entry.name, fold)
            || !repository.is_finish_recovery_tree(current, &plan)?)
    {
        return Err(invalid(not_cleanup_commit()));
    }
    let cleanup_parents = if recovered_tip == folded_tip {
        vec![fold]
    } else {
        vec![fold, recovered_tip]
    };
    if entry.state == "finished" {
        if entry.merged_commit.as_deref() != Some(current.to_string().as_str()) || !already_cleaned
        {
            return Err(invalid(
                "stored finish receipt does not match the origin cleanup commit",
            ));
        }
        return receipt(entry, fold, current, &cleanup_parents, "pruned", None);
    }
    let sidequest_path = Path::new(&entry.path);
    let sidequest_exists = path_exists(sidequest_path)?;
    let check_sidequest = || -> Result<(), SidequestFoldError> {
        if sidequest_exists {
            let child = GitRepository::discover(sidequest_path)?;
            if child.head_commit()? != recovered_tip {
                return Err(invalid(
                    "sidequest checkout does not match the recovery tip",
                ));
            }
            ensure_clean(&child, &entry.name)?;
        }
        Ok(())
    };
    check_sidequest()?;
    if !already_cleaned {
        repository.validate_partial_finish_checkout(&plan)?;
    }
    if options.dry_run {
        return Ok(json!({
            "status": "planned", "name": entry.name, "recoveredFold": fold.to_string(),
            "reservedPaths": reserved, "checkoutPaths": plan.paths(), "preserveLiveMetadata": true,
            "current": current.to_string(), "alreadyCleaned": already_cleaned,
        }));
    }
    if sidequest_exists && !already_cleaned {
        finish_check_boundary(
            Path::new(&entry.repo_root),
            home_dir,
            sidequest_path,
            &entry.name,
            &entry.stream,
            false,
        )?;
        check_sidequest()?;
    }
    let inspection = crate::interlock::inspect_git_interlock_for_repository(repository)
        .map_err(|error| invalid(&format!("could not verify origin interlock: {error}")))?;
    if !inspection.healthy || !inspection.is_managed {
        return Err(invalid(
            "repair the origin Git interlock with sd hooks rebind before finish recovery",
        ));
    }
    let (cleanup, backup) = if already_cleaned {
        (current, None)
    } else {
        repository.require_commit_allowed()?;
        let tree = repository.finish_recovery_tree(&plan)?;
        let signature = current_signature(
            home_dir,
            Path::new(&entry.repo_root),
            Path::new(&entry.repo_root),
        )?;
        let cleanup = repository.commit_object(
            tree,
            &cleanup_parents,
            &cleanup_message(&entry.name, fold),
            &signature,
            &signature,
        )?;
        let backup = repository.recover_partial_finish_checkout(
            &entry.origin_ref,
            current,
            cleanup,
            &plan,
            Some(&stream_ref),
        )?;
        (cleanup, Some(backup))
    };
    let cleanup_status =
        repository.with_finish_recovery_origin(&entry.origin_ref, cleanup, || {
            check_sidequest()?;
            prune_sidequest(PruneSidequestInput {
                repository,
                stream_ref: &stream_ref,
                stream_tip: recovered_tip,
                sidequest_exists,
                sidequest_path,
                home_dir,
                entry,
                merged_commit: cleanup.to_string(),
                from_inside: false,
                retain_receipt: true,
            })
        })?;
    receipt(
        entry,
        fold,
        cleanup,
        &cleanup_parents,
        cleanup_status,
        backup.as_deref(),
    )
}

fn not_cleanup_commit() -> &'static str {
    "origin no longer points to the supplied fold or its metadata cleanup commit"
}

fn cleanup_message(name: &str, fold: Oid) -> String {
    format!("Recover sidequest {name} after fold {fold}")
}

fn receipt(
    entry: &SidequestEntry,
    fold: Oid,
    cleanup: Oid,
    parents: &[Oid],
    status: &str,
    backup: Option<&Path>,
) -> Result<Value, SidequestFoldError> {
    let mut result = finish_receipt(&entry.name, cleanup, parents, status, None);
    result["recoveredFold"] = json!(fold.to_string());
    result["recoveryBackup"] = json!(backup.map(|path| path.to_string_lossy()));
    Ok(result)
}

fn invalid(message: &str) -> SidequestFoldError {
    SidequestFoldError::InvalidInput(message.to_owned())
}
