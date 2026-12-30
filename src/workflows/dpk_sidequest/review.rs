use super::*;

pub(crate) fn review_entries(caller: &WorkspaceContext) -> Result<Vec<SidequestEntry>> {
    let profile = &caller_profile(caller)?;
    let registry = read_profile_sidequests(profile).map_err(failed)?;
    let Some(identity) =
        crate::workspace_init::try_repo_identity_for_repository(&caller.repository)
            .map_err(failed)?
    else {
        return Ok(Vec::new());
    };
    Ok(registry
        .sidequests
        .into_values()
        .filter(|entry| {
            entry.state == "active"
                && entry
                    .repo_identity
                    .as_deref()
                    .is_some_and(|id| same_repo_identity(id, identity.as_str()))
        })
        .collect())
}

pub(crate) fn review_source(root: &Path, selector: &str) -> Result<Option<SidequestEntry>> {
    if crate::workspace_init::try_repo_identity(root)
        .map_err(failed)?
        .is_none()
    {
        return Ok(None);
    }
    let caller = crate::workspace_init::review_workspace(root).map_err(failed)?;
    let mut matches = review_entries(&caller)?.into_iter().filter(|entry| {
        if selector == "." {
            entry.wt_name == caller.worktree
                || path_key(Path::new(&entry.path)) == path_key(&caller.repo_root)
        } else {
            entry.name == selector || entry.stream == selector
        }
    });
    let Some(entry) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(invalid(format!("ambiguous sidequest source {selector}")));
    }
    let selected = selected_entry(&caller, selector, &caller_profile(&caller)?)?;
    if selected != entry {
        return Err(invalid("sidequest source changed during selection"));
    }
    Ok(Some(entry))
}

pub(crate) fn review_payload(root: &Path, entry: &SidequestEntry) -> Result<Vec<Value>> {
    let caller = crate::workspace_init::review_workspace(root).map_err(failed)?;
    let profile = caller_profile(&caller)?;
    let control = profile.join("sidequests.json");
    with_registered_child(
        &caller,
        entry,
        |path| crate::workspace_init::review_workspace(path),
        |child| {
            let paths = WorkspacePaths::new(child.store.workspace_root());
            let marker = paths.merge_transaction_path(&child.worktree);
            let ensure_ready = || {
                if marker.try_exists().map_err(failed)? {
                    return Err(invalid(format!(
                        "sidequest {} refresh is paused; run sd continue or sd abort in the child",
                        entry.name
                    )));
                }
                if paths
                    .unsubmit_transaction_path(&child.worktree)
                    .try_exists()
                    .map_err(failed)?
                {
                    return Err(invalid("sidequest unsubmit transaction is in progress"));
                }
                if entry.landing.is_some()
                    || selected_entry(&caller, &entry.name, &profile)? != *entry
                {
                    return Err(invalid("sidequest source changed or is being finished"));
                }
                Ok(())
            };
            ensure_ready()?;
            let source = Source::Sidequest(entry);
            let (capture, verify) = capture_with_verify_state(child, &source, &control)?;
            let files = records(&capture, "sidequest")?;
            if !verify_capture_unchanged(child, &source, &control, &capture, &verify)? {
                return Err(invalid(
                    "sidequest changed during review; reload the source",
                ));
            }
            ensure_ready()?;
            let base = capture.base.to_string();
            let tip = capture.head.to_string();
            let origin = capture.origin.to_string();
            let mut result = vec![json!({
                "kind":"meta", "source":"sidequest", "previewKind":"sidequest", "previewStream":entry.stream,
                "readOnly":true, "head":tip, "tip":tip, "base":base,
                "sidequest":{"name":entry.name,"entryId":entry.entry_id,"readOnly":true,
                    "base":base,"childTip":tip,"originRef":entry.origin_ref,"originTip":origin,
                    "stale":origin != entry.base_sha}
            })];
            for file in files {
                result.push(crate::dpk_diff::render_payload_file(&file));
            }
            Ok(result)
        },
    )
}
