use super::*;

pub fn changelists(state: &PendingState) -> Vec<String> {
    state.changelists.keys().cloned().collect()
}

pub fn create_changelist(
    state: &mut PendingState,
    name: &str,
    description: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    create_workspace_changelist(state, name, description, timestamp).map_err(Into::into)
}

pub fn delete_changelist(state: &mut PendingState, name: &str) -> Result<(), WorkspaceOpError> {
    if name == DEFAULT_CHANGELIST {
        return Err(WorkspaceOpError::DefaultChangelistCannotBeDeleted);
    }

    let Some(changelist) = state.changelists.get(name) else {
        return Err(WorkspaceOpError::MissingChangelist(name.to_owned()));
    };
    if !changelist.files.is_empty() {
        return Err(WorkspaceOpError::ChangelistHasOpenedFiles {
            name: name.to_owned(),
            count: changelist.files.len(),
        });
    }

    drain_changelist(state, name);
    Ok(())
}

pub fn reword_changelist(
    state: &mut PendingState,
    name: &str,
    description: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let changelist = state
        .changelists
        .get_mut(name)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(name.to_owned()))?;
    changelist.description = description.to_owned();
    changelist.updated_at = timestamp.to_owned();
    Ok(())
}

pub fn select_revert_targets(
    state: &PendingState,
    paths: &[String],
    changelist: Option<&str>,
    all: bool,
) -> Result<Vec<RevertTarget>, WorkspaceOpError> {
    if all && !paths.is_empty() {
        return Err(WorkspaceOpError::RevertAllWithExplicitFiles);
    }

    if !all && paths.is_empty() {
        return Err(WorkspaceOpError::RevertRequiresTargets);
    }
    if let Some(changelist) = changelist {
        require_changelist(state, changelist)?;
    }

    let mut targets = Vec::new();
    let mut seen = BTreeSet::new();
    if all {
        for (name, value) in &state.changelists {
            if changelist.is_some_and(|requested| requested != name) {
                continue;
            }
            for file in &value.files {
                targets.push(RevertTarget {
                    changelist: name.clone(),
                    file: file.clone(),
                });
            }
        }
    } else {
        for path in paths {
            let normalized = normalize_workspace_path(path);
            let is_selector = normalized == "."
                || normalized == "..."
                || normalized.contains('*')
                || normalized.contains('?')
                || normalized.contains("...");
            if is_selector {
                let pattern = if normalized == "." {
                    "..."
                } else {
                    normalized.as_str()
                };
                for (name, value) in &state.changelists {
                    if changelist.is_some_and(|requested| requested != name) {
                        continue;
                    }
                    for file in &value.files {
                        let file_path = normalize_workspace_path(&file.workspace_path);
                        let moved_from_path =
                            file.moved_from.as_deref().map(normalize_workspace_path);
                        let matches_path =
                            |candidate: &str| crate::path_policy::glob_match(pattern, candidate);
                        let matches = matches_path(&file_path)
                            || moved_from_path.as_deref().is_some_and(matches_path);
                        if matches && seen.insert((name.clone(), file_path)) {
                            targets.push(RevertTarget {
                                changelist: name.clone(),
                                file: file.clone(),
                            });
                        }
                    }
                }
                continue;
            }
            let Some((name, file)) = state.changelists.iter().find_map(|(name, value)| {
                if changelist.is_some_and(|requested| requested != name) {
                    return None;
                }
                value.files.iter().find_map(|file| {
                    let matches = normalize_workspace_path(&file.workspace_path) == normalized
                        || file
                            .moved_from
                            .as_deref()
                            .is_some_and(|from| normalize_workspace_path(from) == normalized);
                    matches.then(|| (name.clone(), file.clone()))
                })
            }) else {
                return Err(WorkspaceOpError::FileNotOpened(path.clone()));
            };
            let dedup_key = normalize_workspace_path(&file.workspace_path);
            if !seen.insert((name.clone(), dedup_key)) {
                continue;
            }
            targets.push(RevertTarget {
                changelist: name,
                file,
            });
        }
    }

    for target in &targets {
        if target.file.action != "add"
            && target.file.action != "edit"
            && target.file.action != "delete"
            && target.file.action != "move"
            && target.file.action != crate::workspace::UNTRACK_ACTION
        {
            return Err(WorkspaceOpError::UnsupportedRevertAction {
                path: target.file.workspace_path.clone(),
                action: target.file.action.clone(),
            });
        }
    }
    Ok(targets)
}

pub fn select_submit_targets(
    state: &PendingState,
    changelist: &str,
) -> Result<Vec<SubmitTarget>, WorkspaceOpError> {
    let value = state
        .changelists
        .get(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    if value.files.is_empty() {
        return Err(WorkspaceOpError::SubmitChangelistEmpty(
            changelist.to_owned(),
        ));
    }

    let mut seen_paths = BTreeSet::new();
    let targets = value
        .files
        .iter()
        .filter(|file| seen_paths.insert(normalize_workspace_path(&file.workspace_path)))
        .map(|file| SubmitTarget {
            changelist: changelist.to_owned(),
            file: file.clone(),
        })
        .collect::<Vec<_>>();
    for target in &targets {
        match target.file.action.as_str() {
            "add" | "delete" | "edit" | "move" | crate::workspace::UNTRACK_ACTION => {}
            action => {
                return Err(WorkspaceOpError::UnsupportedSubmitAction {
                    path: target.file.workspace_path.clone(),
                    action: action.to_owned(),
                });
            }
        }
    }
    Ok(targets)
}

pub fn remove_submitted_files(
    state: &mut PendingState,
    changelist: &str,
    paths: &[String],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    remove_submitted_files_with_consumed_siblings(state, changelist, paths, &[], timestamp)
}

pub fn remove_submitted_files_with_consumed_siblings(
    state: &mut PendingState,
    changelist: &str,
    paths: &[String],
    consumed_sibling_paths: &[String],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let normalized_paths = paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect::<BTreeSet<_>>();
    let normalized_consumed_sibling_paths = consumed_sibling_paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect::<BTreeSet<_>>();
    let value = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    let before = value.files.len();
    let mut removed_depot_paths = Vec::new();
    value.files.retain(|file| {
        let remove = normalized_paths.contains(&normalize_workspace_path(&file.workspace_path));
        if remove {
            removed_depot_paths.push(file.depot_path.clone());
        }
        !remove
    });
    if before == value.files.len() {
        return Err(WorkspaceOpError::FileNotOpened(
            paths.first().cloned().unwrap_or_default(),
        ));
    }
    value.updated_at = timestamp.to_owned();
    if let Some(ownership) = state.chunk_ownership.as_mut() {
        for depot_path in &removed_depot_paths {
            drop_assignments(ownership, depot_path, changelist);
        }
    }
    if let Some(ownership) = state.ownership.as_mut() {
        for depot_path in &removed_depot_paths {
            ownership.remove(depot_path);
        }
        if ownership.is_empty() {
            state.ownership = None;
        }
    }
    if !normalized_consumed_sibling_paths.is_empty() {
        let mut protected_sibling_files = BTreeSet::new();
        for (name, sibling) in &state.changelists {
            if name == changelist {
                continue;
            }
            for file in &sibling.files {
                let normalized_path = normalize_workspace_path(&file.workspace_path);
                if normalized_consumed_sibling_paths.contains(&normalized_path)
                    && (has_explicit_chunk_owner(state, &file.depot_path, name)
                        || has_explicit_chunk_owner(state, &file.workspace_path, name))
                {
                    protected_sibling_files.insert((
                        name.clone(),
                        normalized_path,
                        normalize_workspace_path(&file.depot_path),
                    ));
                }
            }
        }
        let mut consumed_sibling_depot_paths = Vec::new();
        for (name, sibling) in &mut state.changelists {
            if name == changelist {
                continue;
            }
            let mut removed_from_sibling = false;
            sibling.files.retain(|file| {
                let normalized_path = normalize_workspace_path(&file.workspace_path);
                let protected = protected_sibling_files.contains(&(
                    name.clone(),
                    normalized_path.clone(),
                    normalize_workspace_path(&file.depot_path),
                ));
                let remove =
                    normalized_consumed_sibling_paths.contains(&normalized_path) && !protected;
                if remove {
                    removed_from_sibling = true;
                    consumed_sibling_depot_paths.push((name.clone(), file.depot_path.clone()));
                }
                !remove
            });
            if removed_from_sibling {
                sibling.updated_at = timestamp.to_owned();
            }
        }
        if let Some(ownership) = state.chunk_ownership.as_mut() {
            for (sibling, depot_path) in consumed_sibling_depot_paths {
                drop_assignments(ownership, &depot_path, &sibling);
            }
        }
    }
    if let Some(ownership) = state.chunk_ownership.as_mut() {
        if ownership.is_empty() {
            state.chunk_ownership = None;
        }
    }
    prune_empty_named_changelists(state);
    Ok(())
}

pub fn remove_reverted_files(
    state: &mut PendingState,
    targets: &[RevertTarget],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let mut opened = BTreeMap::<&str, HashSet<String>>::new();
    for target in targets {
        let Some(changelist) = state.changelists.get(&target.changelist) else {
            return Err(WorkspaceOpError::MissingChangelist(
                target.changelist.clone(),
            ));
        };
        let remaining = opened.entry(&target.changelist).or_insert_with(|| {
            changelist
                .files
                .iter()
                .map(|file| normalize_workspace_path(&file.workspace_path))
                .collect()
        });
        if !remaining.remove(&normalize_workspace_path(&target.file.workspace_path)) {
            return Err(WorkspaceOpError::FileNotOpened(
                target.file.workspace_path.clone(),
            ));
        }
    }
    for (name, remaining) in opened {
        if let Some(changelist) = state.changelists.get_mut(name) {
            changelist
                .files
                .retain(|file| remaining.contains(&normalize_workspace_path(&file.workspace_path)));
            changelist.updated_at = timestamp.to_owned();
        }
    }

    if let Some(ownership) = state.chunk_ownership.as_mut() {
        for target in targets {
            drop_assignments(ownership, &target.file.depot_path, &target.changelist);
        }
        if ownership.is_empty() {
            state.chunk_ownership = None;
        }
    }
    prune_empty_named_changelists(state);
    Ok(())
}

pub fn open_file(
    state: &mut PendingState,
    changelist: &str,
    file: OpenedFile,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    require_changelist(state, changelist)?;
    if file.workspace_path.trim().is_empty() || file.depot_path.trim().is_empty() {
        return Err(WorkspaceOpError::FileNotOpened(file.workspace_path.clone()));
    }
    if find_opened(state, &file.workspace_path).is_some() {
        return Err(WorkspaceOpError::AlreadyOpened(file.workspace_path));
    }

    let changelist_state = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    changelist_state.files.push(file);
    changelist_state.updated_at = timestamp.to_owned();
    Ok(())
}

/// Opens several files with one search of the opened files.
pub(crate) fn open_files(
    state: &mut PendingState,
    changelist: &str,
    files: &[OpenedFile],
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    if files.is_empty() {
        return Ok(());
    }
    require_changelist(state, changelist)?;
    let mut opened = state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .map(|file| normalize_workspace_path(&file.workspace_path))
        .collect::<HashSet<_>>();
    for file in files {
        if file.workspace_path.trim().is_empty() || file.depot_path.trim().is_empty() {
            return Err(WorkspaceOpError::FileNotOpened(file.workspace_path.clone()));
        }
        if !opened.insert(normalize_workspace_path(&file.workspace_path)) {
            return Err(WorkspaceOpError::AlreadyOpened(file.workspace_path.clone()));
        }
    }
    let changelist_state = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    changelist_state.files.extend_from_slice(files);
    changelist_state.updated_at = timestamp.to_owned();
    Ok(())
}

pub fn opened_files(
    state: &PendingState,
    changelist: Option<&str>,
) -> Result<Vec<OpenedView>, WorkspaceOpError> {
    if let Some(changelist) = changelist {
        require_changelist(state, changelist)?;
    }

    Ok(state
        .changelists
        .iter()
        .filter(|(name, _)| changelist.is_none_or(|requested| requested == name.as_str()))
        .flat_map(|(name, value)| {
            value.files.iter().cloned().map(|file| OpenedView {
                changelist: name.clone(),
                file,
            })
        })
        .collect())
}

pub fn reopen_file(
    state: &mut PendingState,
    workspace_path: &str,
    destination: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    require_changelist(state, destination)?;
    let normalized_path = normalize_workspace_path(workspace_path);
    let source = state.changelists.iter().find_map(|(name, changelist)| {
        changelist
            .files
            .iter()
            .any(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
            .then_some(name.clone())
    });
    let Some(source) = source else {
        return Err(WorkspaceOpError::FileNotOpened(workspace_path.to_owned()));
    };
    if source == destination {
        return Err(WorkspaceOpError::AlreadyInChangelist(source));
    }

    let file = state
        .changelists
        .get_mut(&source)
        .and_then(|changelist| {
            changelist
                .files
                .iter()
                .position(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
                .map(|index| changelist.files.remove(index))
        })
        .ok_or_else(|| WorkspaceOpError::FileNotOpened(workspace_path.to_owned()))?;

    let Some(source_changelist) = state.changelists.get_mut(&source) else {
        return Err(WorkspaceOpError::MissingChangelist(source));
    };
    source_changelist.updated_at = timestamp.to_owned();
    let Some(destination_changelist) = state.changelists.get_mut(destination) else {
        return Err(WorkspaceOpError::MissingChangelist(destination.to_owned()));
    };
    destination_changelist.files.push(file);
    destination_changelist.updated_at = timestamp.to_owned();
    Ok(())
}

pub fn assign_file(
    state: &mut PendingState,
    workspace_path: &str,
    destination: &str,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    assign_file_from_source(state, workspace_path, destination, None, timestamp).map(|_| ())
}

pub(crate) fn has_explicit_chunk_owner(
    state: &PendingState,
    depot_path: &str,
    owner: &str,
) -> bool {
    assignments_for(state, depot_path)
        .iter()
        .any(|assignment| assignment.cl == owner)
        || state.chunk_ownership.as_ref().is_some_and(|ownership| {
            let normalized_path = normalize_workspace_path(depot_path);
            ownership.iter().any(|(path, assignments)| {
                normalize_workspace_path(path) == normalized_path
                    && assignments.iter().any(|assignment| assignment.cl == owner)
            })
        })
}

pub(crate) fn has_chunk_assignments(state: &PendingState, depot_path: &str) -> bool {
    !assignments_for(state, depot_path).is_empty()
}

pub fn whole_file_fallback_cl<'a>(state: &'a PendingState, depot_path: &str) -> &'a str {
    let normalized_path = normalize_workspace_path(depot_path);
    let has_chunk_assignments = state.chunk_ownership.as_ref().is_some_and(|ownership| {
        ownership.iter().any(|(path, assignments)| {
            normalize_workspace_path(path) == normalized_path && !assignments.is_empty()
        })
    });
    if has_chunk_assignments {
        return DEFAULT_CHANGELIST;
    }

    let mut sole_changelist = None;
    for (name, changelist) in &state.changelists {
        if changelist
            .files
            .iter()
            .any(|file| normalize_workspace_path(&file.depot_path) == normalized_path)
        {
            match sole_changelist {
                None => sole_changelist = Some(name.as_str()),
                Some(_) => return DEFAULT_CHANGELIST,
            }
        }
    }
    match sole_changelist {
        Some(name) => name,
        None => DEFAULT_CHANGELIST,
    }
}

fn destination_is_sole_owner(state: &PendingState, depot_path: &str, destination: &str) -> bool {
    let normalized_path = normalize_workspace_path(depot_path);
    for (name, changelist) in &state.changelists {
        if name != destination
            && changelist
                .files
                .iter()
                .any(|file| normalize_workspace_path(&file.depot_path) == normalized_path)
        {
            return false;
        }
    }
    if let Some(ownership) = state.chunk_ownership.as_ref() {
        for (path, assignments) in ownership {
            if normalize_workspace_path(path) == normalized_path
                && assignments
                    .iter()
                    .any(|assignment| assignment.cl != destination)
            {
                return false;
            }
        }
    }
    true
}

fn clear_chunk_ownership_for_depot(state: &mut PendingState, depot_path: &str) -> bool {
    let normalized_path = normalize_workspace_path(depot_path);
    let mut cleared = false;
    if let Some(ownership) = state.chunk_ownership.as_mut() {
        ownership.retain(|path, _| {
            if normalize_workspace_path(path) == normalized_path {
                cleared = true;
                false
            } else {
                true
            }
        });
    }
    if state
        .chunk_ownership
        .as_ref()
        .is_some_and(BTreeMap::is_empty)
    {
        state.chunk_ownership = None;
    }
    cleared
}

/// Assigns several files and returns true when the state changed.
///
/// WHY: `assign_file_from_source` searches every opened file several times, so one call for each
/// path of a large changelist was quadratic. A path that is opened once and has no chunk owners
/// only changes its changelist, so all of those paths leave their changelists in one pass.
pub(crate) fn assign_files_from_source(
    state: &mut PendingState,
    workspace_paths: &[String],
    destination: &str,
    selected_source: Option<&str>,
    timestamp: &str,
) -> Result<bool, WorkspaceOpError> {
    let requested = workspace_paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect::<HashSet<_>>();
    let chunked = state
        .chunk_ownership
        .iter()
        .flat_map(|ownership| ownership.keys())
        .map(|path| normalize_workspace_path(path))
        .collect::<HashSet<_>>();
    let mut rows = HashMap::<String, usize>::new();
    for file in state.changelists.values().flat_map(|change| &change.files) {
        let path = normalize_workspace_path(&file.workspace_path);
        if requested.contains(&path) {
            *rows.entry(path).or_default() += 1;
        }
    }
    let mut settled = HashSet::<String>::new();
    let mut moving = HashMap::<String, OpenedFile>::new();
    for (name, change) in &mut state.changelists {
        if selected_source.is_some_and(|source| source != name) {
            continue;
        }
        let before = change.files.len();
        change.files.retain(|file| {
            let path = normalize_workspace_path(&file.workspace_path);
            if rows.get(&path) != Some(&1)
                || chunked.contains(&normalize_workspace_path(&file.depot_path))
            {
                return true;
            }
            if name == destination {
                settled.insert(path);
                return true;
            }
            moving.insert(path, file.clone());
            false
        });
        if change.files.len() != before {
            change.updated_at = timestamp.to_owned();
        }
    }
    let mut assigned = false;
    // INVARIANT: An assign that moves nothing keeps empty named changelists.
    let any_move = !moving.is_empty();
    for workspace_path in workspace_paths {
        let path = normalize_workspace_path(workspace_path);
        if settled.contains(&path) {
            continue;
        }
        let Some(mut file) = moving.remove(&path) else {
            assigned |= assign_file_from_source(
                state,
                workspace_path,
                destination,
                selected_source,
                timestamp,
            )?;
            continue;
        };
        if !state.changelists.contains_key(destination) {
            create_workspace_changelist(state, destination, "", timestamp)?;
        }
        let change = state
            .changelists
            .get_mut(destination)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(destination.to_owned()))?;
        file.auto = Some(false);
        change.files.push(file);
        change.updated_at = timestamp.to_owned();
        settled.insert(path);
        assigned = true;
    }
    if any_move {
        prune_empty_named_changelists(state);
    }
    Ok(assigned)
}

pub(crate) fn assign_file_from_source(
    state: &mut PendingState,
    workspace_path: &str,
    destination: &str,
    selected_source: Option<&str>,
    timestamp: &str,
) -> Result<bool, WorkspaceOpError> {
    let normalized_path = normalize_workspace_path(workspace_path);
    let source = state.changelists.iter().find_map(|(name, changelist)| {
        if selected_source.is_some_and(|source| source != name) {
            return None;
        }
        changelist
            .files
            .iter()
            .any(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
            .then_some(name.clone())
    });
    let Some(source) = source else {
        return Err(WorkspaceOpError::FileNotOpened(workspace_path.to_owned()));
    };
    let file = state
        .changelists
        .get(&source)
        .and_then(|changelist| {
            changelist
                .files
                .iter()
                .find(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
        })
        .cloned()
        .ok_or_else(|| WorkspaceOpError::FileNotOpened(workspace_path.to_owned()))?;
    let matches_path = |candidate: &OpenedFile| {
        normalize_workspace_path(&candidate.workspace_path) == normalized_path
    };
    for candidate in state
        .changelists
        .values()
        .flat_map(|change| &change.files)
        .filter(|candidate| matches_path(candidate))
    {
        if candidate.action != file.action
            || candidate.file_type != file.file_type
            || candidate.have_rev != file.have_rev
            || normalize_workspace_path(&candidate.depot_path)
                != normalize_workspace_path(&file.depot_path)
        {
            return Err(WorkspaceOpError::ConflictingOpenedAliases(
                workspace_path.to_owned(),
            ));
        }
    }
    // WHY: Explicit chunk owners are intentional, not stale whole-file aliases.
    let owners = state
        .changelists
        .iter()
        .filter(|(name, change)| {
            change.files.iter().any(|candidate| {
                matches_path(candidate)
                    && (*name == &source
                        || *name == destination
                        || !has_explicit_chunk_owner(state, &candidate.depot_path, name))
            })
        })
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    let rows = owners
        .iter()
        .map(|name| {
            state.changelists[name]
                .files
                .iter()
                .filter(|candidate| matches_path(candidate))
                .count()
        })
        .sum::<usize>();
    if source == destination && rows == 1 {
        if destination_is_sole_owner(state, &file.depot_path, destination) {
            let cleared = clear_chunk_ownership_for_depot(state, &file.depot_path);
            if cleared {
                if let Some(destination_changelist) = state.changelists.get_mut(destination) {
                    destination_changelist.updated_at = timestamp.to_owned();
                }
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if !state.changelists.contains_key(destination) {
        create_workspace_changelist(state, destination, "", timestamp)?;
    }
    let mut selected = state.changelists[destination]
        .files
        .iter()
        .find(|candidate| matches_path(candidate))
        .cloned()
        .unwrap_or_else(|| file.clone());
    for name in &owners {
        let change = state
            .changelists
            .get_mut(name)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(name.clone()))?;
        let removed = change
            .files
            .iter()
            .filter(|candidate| matches_path(candidate))
            .map(|candidate| candidate.depot_path.clone())
            .collect::<Vec<_>>();
        change.files.retain(|candidate| !matches_path(candidate));
        change.updated_at = timestamp.to_owned();
        if name != destination {
            if let Some(ownership) = state.chunk_ownership.as_mut() {
                for depot in removed {
                    drop_assignments(ownership, &depot, name);
                }
            }
        }
    }
    if state
        .chunk_ownership
        .as_ref()
        .is_some_and(BTreeMap::is_empty)
    {
        state.chunk_ownership = None;
    }
    selected.auto = Some(false);
    state
        .changelists
        .get_mut(destination)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(destination.to_owned()))?
        .files
        .push(selected);
    state
        .changelists
        .get_mut(destination)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(destination.to_owned()))?
        .updated_at = timestamp.to_owned();
    if destination_is_sole_owner(state, &file.depot_path, destination) {
        clear_chunk_ownership_for_depot(state, &file.depot_path);
    }
    prune_empty_named_changelists(state);
    Ok(true)
}

pub fn chunks_for_file(
    state: &PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    fallback_cl: &str,
) -> Vec<ChunkView> {
    let assignments = assignments_for(state, depot_path);
    chunk_views(head, work, assignments, fallback_cl)
}

pub fn file_visible_for_changelist(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    head: Option<&[u8]>,
    work: Option<&[u8]>,
) -> bool {
    let assignments = assignments_for(state, &file.depot_path);
    if assignments.is_empty()
        || !matches!(file.action.as_str(), "edit" | "move")
        || file.file_type != "text"
    {
        return true;
    }
    let (Some(head), Some(work)) = (head, work) else {
        return true;
    };
    chunk_views(head, work, assignments, DEFAULT_CL)
        .iter()
        .any(|view| view.cl == changelist)
}

pub fn file_visible_for_changelist_from_repository(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    repository: &GitRepository,
) -> Result<bool, GitRepositoryError> {
    let assignments = assignments_for(state, &file.depot_path);
    if assignments.is_empty()
        || !matches!(file.action.as_str(), "edit" | "move")
        || file.file_type != "text"
    {
        return Ok(true);
    }

    let head_path = repository_relative_path(repository, file.head_workspace_path());
    let work_path = repository_relative_path(repository, &file.workspace_path);
    let Some(head) = repository.read_head_worktree_form(&head_path)? else {
        return Ok(true);
    };
    let Some(work) = repository.read_worktree_bytes(&work_path)? else {
        return Ok(true);
    };
    Ok(file_visible_for_changelist(
        state,
        changelist,
        file,
        Some(&head),
        Some(&work),
    ))
}

pub fn file_has_visible_chunks_for_changelist(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    head: Option<&[u8]>,
    work: Option<&[u8]>,
) -> bool {
    if assignments_for(state, &file.depot_path).is_empty() {
        return false;
    }
    file_visible_for_changelist(state, changelist, file, head, work)
}

pub fn file_has_visible_chunks_for_changelist_from_repository(
    state: &PendingState,
    changelist: &str,
    file: &OpenedFile,
    repository: &GitRepository,
) -> Result<bool, GitRepositoryError> {
    if assignments_for(state, &file.depot_path).is_empty() {
        return Ok(false);
    }
    file_visible_for_changelist_from_repository(state, changelist, file, repository)
}

/// Warns about lines that a changelist lost because they were edited after their assignment.
pub fn edited_chunk_warnings(
    state: &PendingState,
    repository: &GitRepository,
) -> Result<Vec<String>, GitRepositoryError> {
    let mut seen = BTreeSet::new();
    let mut warnings = Vec::new();
    for file in state.changelists.values().flat_map(|value| &value.files) {
        let assignments = assignments_for(state, &file.depot_path);
        if assignments.is_empty()
            || !matches!(file.action.as_str(), "edit" | "move")
            || file.file_type != "text"
            || !seen.insert(normalize_workspace_path(&file.depot_path))
        {
            continue;
        }
        let head_path = repository_relative_path(repository, file.head_workspace_path());
        let work_path = repository_relative_path(repository, &file.workspace_path);
        let (Some(head), Some(work)) = (
            repository.read_head_worktree_form(&head_path)?,
            repository.read_worktree_bytes(&work_path)?,
        ) else {
            continue;
        };
        let hunks = crate::workspace_ops::chunk_carry::undecided_hunks(
            &crate::chunks::align_lines(&head, &work),
            assignments,
            DEFAULT_CL,
        );
        if !hunks.is_empty() {
            warnings.push(crate::workspace_ops::chunk_carry::edited_hunks_message(
                "chunk ownership needs a decision",
                &file.workspace_path,
                &hunks,
            ));
        }
    }
    Ok(warnings)
}

pub fn chunk_for_file(
    state: &PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    index: usize,
    fallback_cl: &str,
) -> Result<ChunkView, WorkspaceOpError> {
    let chunks = chunks_for_file(state, depot_path, head, work, fallback_cl);
    chunks
        .get(index)
        .cloned()
        .ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: chunks.len(),
        })
}

pub fn assign_chunk(
    state: &mut PendingState,
    request: ChunkAssignmentRequest<'_>,
) -> Result<ChunkView, WorkspaceOpError> {
    let ChunkAssignmentRequest {
        depot_path,
        head,
        work,
        index,
        changelist,
        fallback_cl,
        timestamp,
    } = request;
    require_changelist(state, changelist)?;
    let effective_fallback = if fallback_cl == changelist {
        DEFAULT_CHANGELIST
    } else {
        fallback_cl
    };
    let opened = state
        .changelists
        .values()
        .flat_map(|value| &value.files)
        .find(|file| file.depot_path == depot_path)
        .cloned();
    if opened.is_some() {
        require_changelist(state, effective_fallback)?;
    }
    let aligned = crate::chunks::align_lines(head, work);
    let mut change_count = 0usize;
    let mut target = None;
    for segment in &aligned {
        if let crate::chunks::DiffSegment::Change {
            head_start,
            head_lines,
            new_lines,
            ..
        } = segment
        {
            if change_count == index {
                target = Some((*head_start, head_lines.as_slice(), new_lines.as_slice()));
            }
            change_count += 1;
        }
    }
    let (segment_head_start, segment_head_lines, segment_new_lines) =
        target.ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: change_count,
        })?;
    let head_start =
        u64::try_from(segment_head_start).map_err(|_| WorkspaceOpError::InvalidChunkIndex {
            index,
            available: change_count,
        })?;
    let head_lines = u64::try_from(segment_head_lines.len()).map_err(|_| {
        WorkspaceOpError::InvalidChunkIndex {
            index,
            available: change_count,
        }
    })?;
    let assignment = ChunkAssignment {
        head_start,
        head_lines,
        cl: changelist.to_owned(),
        sig: Some(chunk_signature(segment_head_lines, segment_new_lines)),
    };

    let ownership = state.chunk_ownership.get_or_insert_with(BTreeMap::new);
    let assignments = ownership.entry(depot_path.to_owned()).or_default();
    crate::workspace_ops::chunk_carry::forget_edited_claims(
        &aligned,
        assignments,
        segment_head_start,
        segment_head_lines.len(),
    );
    if effective_fallback != DEFAULT_CHANGELIST {
        let mut change_idx = 0usize;
        for segment in &aligned {
            if let crate::chunks::DiffSegment::Change {
                head_start,
                head_lines,
                new_lines,
                ..
            } = segment
            {
                if change_idx != index {
                    let fallback_head_start = u64::try_from(*head_start).map_err(|_| {
                        WorkspaceOpError::InvalidChunkIndex {
                            index: change_idx,
                            available: change_count,
                        }
                    })?;
                    let fallback_head_lines = u64::try_from(head_lines.len()).map_err(|_| {
                        WorkspaceOpError::InvalidChunkIndex {
                            index: change_idx,
                            available: change_count,
                        }
                    })?;
                    let already_assigned = assignments.iter().any(|existing| {
                        existing.head_start == fallback_head_start
                            && existing.head_lines == fallback_head_lines
                    });
                    if !already_assigned {
                        assignments.push(ChunkAssignment {
                            head_start: fallback_head_start,
                            head_lines: fallback_head_lines,
                            cl: effective_fallback.to_owned(),
                            sig: Some(chunk_signature(head_lines, new_lines)),
                        });
                    }
                }
                change_idx += 1;
            }
        }
    }
    assignments.retain(|existing| {
        existing.head_start != assignment.head_start || existing.head_lines != assignment.head_lines
    });
    assignments.push(assignment);
    if let Some(mut file) = opened {
        file.auto = Some(false);
        file.opened_at = timestamp.to_owned();
        // WHY: File membership lets submit and revert reach chunk ownership.
        let normalized_depot_path = normalize_workspace_path(depot_path);
        let value = state
            .changelists
            .get_mut(effective_fallback)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(effective_fallback.to_owned()))?;
        if !value
            .files
            .iter()
            .any(|entry| normalize_workspace_path(&entry.depot_path) == normalized_depot_path)
        {
            value.files.push(file.clone());
            value.updated_at = timestamp.to_owned();
        }
        let value = state
            .changelists
            .get_mut(changelist)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
        if !value
            .files
            .iter()
            .any(|entry| normalize_workspace_path(&entry.depot_path) == normalized_depot_path)
        {
            value.files.push(file.clone());
            value.updated_at = timestamp.to_owned();
        }
    }
    let changelist_state = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    changelist_state.updated_at = timestamp.to_owned();

    crate::chunks::chunk_views_from_segments(
        &aligned,
        assignments_for(state, depot_path),
        effective_fallback,
    )
    .into_iter()
    .nth(index)
    .ok_or(WorkspaceOpError::InvalidChunkIndex {
        index,
        available: change_count,
    })
}

pub fn assign_chunks(
    state: &mut PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    changelist: &str,
    fallback_cl: &str,
    timestamp: &str,
) -> Result<usize, WorkspaceOpError> {
    require_changelist(state, changelist)?;
    let segments = change_segments(head, work);
    let count = segments.len();
    if count == 0 {
        return Ok(0);
    }
    let opened = state
        .changelists
        .values()
        .flat_map(|value| &value.files)
        .find(|file| file.depot_path == depot_path)
        .cloned();
    if opened.is_some() {
        require_changelist(state, fallback_cl)?;
    }

    let mut new_assignments = Vec::with_capacity(count);
    let mut replaced_anchors = std::collections::HashSet::with_capacity(count);
    for (index, segment) in segments.iter().enumerate() {
        let head_start =
            u64::try_from(segment.head_start).map_err(|_| WorkspaceOpError::InvalidChunkIndex {
                index,
                available: count,
            })?;
        let head_lines = u64::try_from(segment.head_lines.len()).map_err(|_| {
            WorkspaceOpError::InvalidChunkIndex {
                index,
                available: count,
            }
        })?;
        replaced_anchors.insert((head_start, head_lines));
        new_assignments.push(ChunkAssignment {
            head_start,
            head_lines,
            cl: changelist.to_owned(),
            sig: Some(chunk_signature(&segment.head_lines, &segment.new_lines)),
        });
    }

    let ownership = state.chunk_ownership.get_or_insert_with(BTreeMap::new);
    let assignments = ownership.entry(depot_path.to_owned()).or_default();
    assignments
        .retain(|existing| !replaced_anchors.contains(&(existing.head_start, existing.head_lines)));
    assignments.extend(new_assignments);

    if let Some(mut file) = opened {
        file.auto = Some(false);
        file.opened_at = timestamp.to_owned();
        for name in [fallback_cl, changelist] {
            let value = state
                .changelists
                .get_mut(name)
                .ok_or_else(|| WorkspaceOpError::MissingChangelist(name.to_owned()))?;
            if !value
                .files
                .iter()
                .any(|entry| entry.depot_path == depot_path)
            {
                value.files.push(file.clone());
                value.updated_at = timestamp.to_owned();
            }
        }
    }
    let changelist_state = state
        .changelists
        .get_mut(changelist)
        .ok_or_else(|| WorkspaceOpError::MissingChangelist(changelist.to_owned()))?;
    changelist_state.updated_at = timestamp.to_owned();
    Ok(count)
}

pub fn unassign_chunk(
    state: &mut PendingState,
    depot_path: &str,
    head: &[u8],
    work: &[u8],
    index: usize,
    timestamp: &str,
) -> Result<(), WorkspaceOpError> {
    let segments = change_segments(head, work);
    let segment = segments
        .get(index)
        .ok_or(WorkspaceOpError::InvalidChunkIndex {
            index,
            available: segments.len(),
        })?;
    let Some(ownership) = state.chunk_ownership.as_mut() else {
        return Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index,
        });
    };
    let Some(assignments) = ownership.get_mut(depot_path) else {
        return Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index,
        });
    };
    let before = assignments.len();
    let forgotten = crate::workspace_ops::chunk_carry::forget_edited_claims(
        &crate::chunks::align_lines(head, work),
        assignments,
        segment.head_start,
        segment.head_lines.len(),
    );
    let affected_changelists = assignments
        .iter()
        .filter(|assignment| {
            usize::try_from(assignment.head_start).ok() == Some(segment.head_start)
                && usize::try_from(assignment.head_lines).ok() == Some(segment.head_lines.len())
        })
        .chain(&forgotten)
        .map(|assignment| assignment.cl.clone())
        .collect::<BTreeSet<_>>();
    assignments.retain(|assignment| {
        usize::try_from(assignment.head_start).ok() != Some(segment.head_start)
            || usize::try_from(assignment.head_lines).ok() != Some(segment.head_lines.len())
    });
    if assignments.len() == before {
        return Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index,
        });
    }
    let remaining_changelists = assignments
        .iter()
        .map(|assignment| assignment.cl.clone())
        .collect::<BTreeSet<_>>();
    if assignments.is_empty() {
        ownership.remove(depot_path);
    }
    if ownership.is_empty() {
        state.chunk_ownership = None;
    }
    let mut removed_file = false;
    for name in affected_changelists {
        if name == DEFAULT_CL || remaining_changelists.contains(&name) {
            continue;
        }
        if let Some(value) = state.changelists.get_mut(&name) {
            let before = value.files.len();
            value.files.retain(|file| file.depot_path != depot_path);
            removed_file |= before != value.files.len();
        }
    }
    update_all_changelists(state, timestamp);
    if removed_file {
        prune_empty_named_changelists(state);
    }
    Ok(())
}

pub fn staged_index(entries: &[GitIndexEntry]) -> Result<StagedIndexView, WorkspaceOpError> {
    let mut stages_by_path: BTreeMap<String, BTreeSet<i32>> = BTreeMap::new();
    for entry in entries {
        if entry.path.is_empty() {
            return Err(WorkspaceOpError::EmptyIndexPath);
        }
        if !(0..=3).contains(&entry.stage) {
            return Err(WorkspaceOpError::InvalidIndexStage {
                path: entry.path.clone(),
                stage: entry.stage,
            });
        }
        let stages = stages_by_path.entry(entry.path.clone()).or_default();
        if entry.stage == 0 && !stages.insert(0) {
            return Err(WorkspaceOpError::DuplicateIndexEntry(entry.path.clone()));
        }
        stages.insert(entry.stage);
    }

    let mut staged_paths = Vec::new();
    let mut conflicted_paths = Vec::new();
    for (path, stages) in stages_by_path {
        if stages.iter().any(|stage| *stage != 0) {
            conflicted_paths.push(path);
        } else {
            staged_paths.push(path);
        }
    }
    Ok(StagedIndexView {
        staged_paths,
        conflicted_paths,
    })
}

pub fn require_staged_index(
    entries: &[GitIndexEntry],
    workspace_path: &str,
) -> Result<(), WorkspaceOpError> {
    let view = staged_index(entries)?;
    let normalized_path = normalize_workspace_path(workspace_path);
    if view
        .conflicted_paths
        .iter()
        .any(|path| normalize_workspace_path(path) == normalized_path)
    {
        return Err(WorkspaceOpError::ConflictedIndexPath(
            workspace_path.to_owned(),
        ));
    }
    if view
        .staged_paths
        .iter()
        .any(|path| normalize_workspace_path(path) == normalized_path)
    {
        return Ok(());
    }
    Err(WorkspaceOpError::MissingStagedPath(
        workspace_path.to_owned(),
    ))
}

pub fn staged_opened_files(
    state: &PendingState,
    entries: &[GitIndexEntry],
    changelist: Option<&str>,
) -> Result<Vec<OpenedView>, WorkspaceOpError> {
    let index = staged_index(entries)?;
    let paths: BTreeSet<String> = index
        .staged_paths
        .iter()
        .map(|path| normalize_workspace_path(path))
        .collect();
    Ok(opened_files(state, changelist)?
        .into_iter()
        .filter(|opened| paths.contains(&normalize_workspace_path(&opened.file.workspace_path)))
        .collect())
}

pub fn staged_opened_files_from_repository(
    state: &PendingState,
    repository: &GitRepository,
    changelist: Option<&str>,
) -> Result<Vec<OpenedView>, GitRepositoryError> {
    let opened = opened_files(state, changelist).map_err(|error| {
        GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "WorkspaceOperation".to_owned(),
            message: error.to_string(),
        })
    })?;
    if opened.is_empty() {
        return Ok(Vec::new());
    }
    // WHY: staged_opened_files only needs index-vs-HEAD and conflict state, not a full worktree scan.
    let entries = repository.staged_index_entries()?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }

    let mut normalized_state = state.clone();
    for changelist_state in normalized_state.changelists.values_mut() {
        for file in &mut changelist_state.files {
            file.workspace_path = repository_relative_path(repository, &file.workspace_path)
                .to_string_lossy()
                .into_owned();
        }
    }
    let normalized_staged =
        staged_opened_files(&normalized_state, &entries, changelist).map_err(|error| {
            GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "WorkspaceOperation".to_owned(),
                message: error.to_string(),
            })
        })?;
    let staged_paths: BTreeSet<String> = normalized_staged
        .into_iter()
        .map(|opened| opened.file.workspace_path)
        .collect();

    Ok(opened
        .into_iter()
        .filter(|opened| {
            let path = repository_relative_path(repository, &opened.file.workspace_path)
                .to_string_lossy()
                .into_owned();
            staged_paths.contains(&path)
        })
        .collect())
}

fn require_changelist(state: &PendingState, name: &str) -> Result<(), WorkspaceOpError> {
    if state.changelists.contains_key(name) {
        Ok(())
    } else {
        Err(WorkspaceOpError::MissingChangelist(name.to_owned()))
    }
}

fn find_opened<'a>(state: &'a PendingState, workspace_path: &str) -> Option<&'a OpenedFile> {
    let normalized_path = normalize_workspace_path(workspace_path);
    state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .find(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
}

fn repository_relative_path(repository: &GitRepository, workspace_path: &str) -> PathBuf {
    let normalized_workspace_path = normalize_workspace_path(workspace_path);
    let workspace_path = Path::new(&normalized_workspace_path);
    let Some(worktree) = repository.info().worktree.as_deref() else {
        return workspace_path.to_path_buf();
    };
    if workspace_path.is_absolute() {
        PathBuf::from(rel_repo_path(workspace_path, worktree))
    } else {
        PathBuf::from(rel_repo_path(&worktree.join(workspace_path), worktree))
    }
}

fn assignments_for<'a>(state: &'a PendingState, depot_path: &str) -> &'a [ChunkAssignment] {
    let Some(ownership) = state.chunk_ownership.as_ref() else {
        return &[];
    };
    if let Some(assignments) = ownership.get(depot_path) {
        return assignments.as_slice();
    }
    let normalized_path = normalize_workspace_path(depot_path);
    ownership
        .iter()
        .find_map(|(path, assignments)| {
            (normalize_workspace_path(path) == normalized_path).then_some(assignments.as_slice())
        })
        .unwrap_or(&[])
}

fn update_all_changelists(state: &mut PendingState, timestamp: &str) {
    for changelist in state.changelists.values_mut() {
        changelist.updated_at = timestamp.to_owned();
    }
}
