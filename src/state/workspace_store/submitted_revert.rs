use super::*;

use std::collections::{BTreeSet, HashMap, HashSet};

impl WorkspaceStore {
    pub fn revert_submitted_change(
        &self,
        repo_root: &Path,
        repository: &GitRepository,
        clone_prefix: &str,
        target: git2::Oid,
        force: bool,
        timestamp: &str,
    ) -> Result<SubmittedRevertResult, WorkspaceStoreError> {
        self.revert_submitted_change_with_pending_writer(
            SubmittedRevertRequest {
                repo_root,
                repository,
                clone_prefix,
                target,
                force,
                timestamp,
            },
            sidecar::write_pending,
        )
    }

    pub(super) fn revert_submitted_change_with_pending_writer<F>(
        &self,
        request: SubmittedRevertRequest<'_>,
        write_pending: F,
    ) -> Result<SubmittedRevertResult, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        let pending_path = self.pending_path();
        let counter_path = self.counter_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(request.timestamp);
        let repo_root = request.repo_root.to_path_buf();
        let repository = request.repository;
        let clone_prefix = request.clone_prefix.to_owned();
        let target = request.target;
        let force = request.force;
        let timestamp = request.timestamp.to_owned();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let pending_before = match fs::read(&pending_path) {
                    Ok(bytes) => Some(bytes),
                    Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                    Err(source) => {
                        return Err(MutationError::Filesystem {
                            path: pending_path.clone(),
                            source,
                        });
                    }
                };
                let counter_before = match fs::read(&counter_path) {
                    Ok(bytes) => Some(bytes),
                    Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                    Err(source) => {
                        return Err(MutationError::Filesystem {
                            path: counter_path.clone(),
                            source,
                        });
                    }
                };
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                let parents = repository
                    .commit_parents(target)
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let parent = match parents.as_slice() {
                    [] => {
                        return Err(MutationError::Git(format!(
                            "cannot revert initial commit {target} (no parent)."
                        )));
                    }
                    [parent] => *parent,
                    parents => {
                        return Err(MutationError::Git(format!(
                            "cannot revert merge commit {target} (has {} parents).",
                            parents.len()
                        )));
                    }
                };
                let head = repository
                    .head_commit()
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let diff = repository
                    .diff_commits(parent, target)
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let worktree_status = repository
                    .worktree_status()
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let opened =
                    workspace_ops::opened_files(&state, None).map_err(MutationError::Workspace)?;
                let mut inverses = Vec::new();
                for entry in diff {
                    let (path, action, parent_blob, target_blob) = match entry.status {
                        git2::Delta::Added => {
                            (entry.new_path, "delete", entry.old_oid, entry.new_oid)
                        }
                        git2::Delta::Deleted => {
                            (entry.old_path, "add", entry.old_oid, entry.new_oid)
                        }
                        git2::Delta::Modified => (
                            entry.new_path.or(entry.old_path),
                            "edit",
                            entry.old_oid,
                            entry.new_oid,
                        ),
                        git2::Delta::Typechange => (
                            entry.new_path.or(entry.old_path),
                            "edit",
                            entry.old_oid,
                            entry.new_oid,
                        ),
                        status => {
                            return Err(MutationError::Git(format!(
                                "unsupported submitted revert diff status {status:?}."
                            )));
                        }
                    };
                    let path = path.ok_or_else(|| {
                        MutationError::Git(format!(
                            "submitted revert diff status {:?} is missing its path.",
                            entry.status
                        ))
                    })?;
                    let normalized_path = normalize_workspace_path(&path);
                    if let Some(existing) = opened.iter().find(|opened| {
                        normalize_workspace_path(&opened.file.workspace_path) == normalized_path
                    }) {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - already opened for {} in change {}.",
                            existing.file.action, existing.changelist
                        )));
                    }
                    if worktree_status.iter().any(|entry| {
                        normalize_workspace_path(&entry.path) == normalized_path
                            && (!entry.staged.is_empty() || entry.conflicted)
                    }) {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - has staged changes in the git index."
                        )));
                    }
                    let parent_mode = repository
                        .read_file_mode_at(parent, &path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    let target_mode = repository
                        .read_file_mode_at(target, &path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    if [parent_mode, target_mode]
                        .into_iter()
                        .any(|mode| !matches!(mode, GitFileMode::Regular | GitFileMode::Missing))
                    {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - unsupported file mode or type for submitted revert."
                        )));
                    }
                    let worktree_mode = repository
                        .read_worktree_file_mode(&path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    if !matches!(worktree_mode, GitFileMode::Regular | GitFileMode::Missing) {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - unsupported file mode or type in working tree."
                        )));
                    }
                    let current_blob = repository
                        .lookup_blob_at(head, &path)
                        .map_err(|error| MutationError::Git(error.to_string()))?;
                    if !force && current_blob != target_blob {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - has been modified since change {target}."
                        )));
                    }
                    let absolute_path = repo_root.join(&path);
                    if action == "add" && fs::metadata(&absolute_path).is_ok() {
                        return Err(MutationError::Git(format!(
                            "//depot/{path} - path already exists in working tree; \
                             would overwrite untracked file."
                        )));
                    }
                    let replacement = match action {
                        "delete" => None,
                        "add" | "edit" => {
                            let _parent_blob = parent_blob.ok_or_else(|| {
                                MutationError::Git(format!("parent blob missing for {path}."))
                            })?;
                            Some(
                                repository
                                    .read_blob_worktree_form(_parent_blob, &path)
                                    .map_err(|error| MutationError::Git(error.to_string()))?,
                            )
                        }
                        _ => unreachable!(),
                    };
                    let before = match fs::read(&absolute_path) {
                        Ok(bytes) => Some(bytes),
                        Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                        Err(source) => {
                            return Err(MutationError::Filesystem {
                                path: absolute_path.clone(),
                                source,
                            });
                        }
                    };
                    inverses.push(SubmittedInverse {
                        path,
                        absolute_path,
                        action: action.to_owned(),
                        current_blob,
                        replacement,
                        before,
                    });
                }
                if inverses.is_empty() {
                    return Err(MutationError::Git(format!(
                        "change {target} has no files to revert."
                    )));
                }

                let mut sequence = counter_before
                    .as_deref()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .and_then(|value| value.trim().parse::<u64>().ok())
                    .filter(|value| *value >= 1)
                    .unwrap_or(1);
                let changelist = loop {
                    let candidate = format!("{clone_prefix}.{sequence}");
                    if !state.changelists.contains_key(&candidate) {
                        break candidate;
                    }
                    sequence = sequence.checked_add(1).ok_or_else(|| {
                        MutationError::Git("changelist counter exhausted.".to_owned())
                    })?;
                };
                let next_sequence = sequence.checked_add(1).ok_or_else(|| {
                    MutationError::Git("changelist counter exhausted.".to_owned())
                })?;
                let next_counter = format!("{next_sequence}\n");
                if let Err(source) = fs::write(&counter_path, next_counter.as_bytes()) {
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    return Err(MutationError::Filesystem {
                        path: counter_path.clone(),
                        source,
                    });
                }

                let description = format!("Revert of change {target}.");
                if let Err(error) = workspace_ops::create_changelist(
                    &mut state,
                    &changelist,
                    &description,
                    &timestamp,
                ) {
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    return Err(MutationError::Workspace(error));
                }
                let Some(changelist_state) = state.changelists.get_mut(&changelist) else {
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    return Err(MutationError::Workspace(
                        WorkspaceOpError::MissingChangelist(changelist.clone()),
                    ));
                };
                for inverse in &inverses {
                    changelist_state.files.push(OpenedFile {
                        workspace_path: inverse.path.clone(),
                        depot_path: format!("//depot/{}", inverse.path),
                        action: inverse.action.clone(),
                        file_type: "text".to_owned(),
                        have_rev: inverse
                            .current_blob
                            .map_or_else(|| "0".to_owned(), |oid| oid.to_string()),
                        opened_at: timestamp.clone(),
                        auto: None,
                        moved_from: None,
                    });
                }
                changelist_state.updated_at = timestamp.clone();

                let original_files = inverses
                    .iter()
                    .map(|inverse| (inverse.absolute_path.clone(), inverse.before.clone()))
                    .collect::<Vec<_>>();
                let mut created_directories = Vec::new();
                for inverse in &inverses {
                    let result = match &inverse.replacement {
                        Some(bytes) => {
                            let missing_directories =
                                Self::missing_parent_directories(&inverse.absolute_path);
                            if let Some(parent) = inverse.absolute_path.parent() {
                                if let Err(source) = fs::create_dir_all(parent) {
                                    created_directories.extend(missing_directories);
                                    Self::restore_files_and_directories(
                                        &original_files,
                                        &created_directories,
                                    )?;
                                    Self::restore_files(&[(
                                        counter_path.clone(),
                                        counter_before.clone(),
                                    )])?;
                                    return Err(MutationError::Filesystem {
                                        path: inverse.absolute_path.clone(),
                                        source,
                                    });
                                }
                            }
                            for directory in missing_directories {
                                if !created_directories.contains(&directory) {
                                    created_directories.push(directory);
                                }
                            }
                            fs::write(&inverse.absolute_path, bytes)
                        }
                        None => match fs::remove_file(&inverse.absolute_path) {
                            Ok(()) => Ok(()),
                            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
                            Err(source) => Err(source),
                        },
                    };
                    if let Err(source) = result {
                        Self::restore_files_and_directories(&original_files, &created_directories)?;
                        Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                        return Err(MutationError::Filesystem {
                            path: inverse.absolute_path.clone(),
                            source,
                        });
                    }
                }
                if let Err(error) = write_pending(&pending_path, &state) {
                    Self::restore_files_and_directories(&original_files, &created_directories)?;
                    Self::restore_files(&[(counter_path.clone(), counter_before.clone())])?;
                    Self::restore_files(&[(pending_path.clone(), pending_before.clone())])?;
                    return Err(MutationError::Sidecar(error));
                }

                Ok(SubmittedRevertResult {
                    changelist,
                    target: target.to_string(),
                    paths: inverses.into_iter().map(|inverse| inverse.path).collect(),
                })
            },
        ))
    }

    pub fn submit_added_files(
        &self,
        changelist: &str,
        paths: &[String],
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::remove_submitted_files(state, changelist, paths, timestamp)
        })
    }

    pub fn submit_added_files_with_consumed_siblings(
        &self,
        changelist: &str,
        paths: &[String],
        consumed_sibling_paths: &[String],
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::remove_submitted_files_with_consumed_siblings(
                state,
                changelist,
                paths,
                consumed_sibling_paths,
                timestamp,
            )
        })
    }

    pub fn record_submitted_head(
        &self,
        head: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        let lock_path = self.lock_path();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::submit(),
            || self.record_submitted_head_unlocked(head, timestamp),
        ))
    }

    pub(super) fn record_submitted_head_unlocked(
        &self,
        head: &str,
        timestamp: &str,
    ) -> Result<(), MutationError> {
        let state_path = self.paths.state_path(&self.worktree);
        let (mut state, _) = sidecar::read_state_strict(
            &state_path,
            WorkspaceState {
                version: STATE_VERSION,
                last_known_head: None,
                last_reconcile_at: None,
                stale_checkout: None,
            },
        )
        .map_err(MutationError::Sidecar)?;
        state.last_known_head = Some(head.to_owned());
        state.last_reconcile_at = Some(timestamp.to_owned());
        sidecar::write_state(&state_path, &state).map_err(MutationError::Sidecar)?;
        Ok(())
    }

    pub fn open_file(
        &self,
        changelist: &str,
        file: OpenedFile,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::open_file(state, changelist, file, timestamp)
        })
    }

    fn restore_files(files: &[(PathBuf, Option<Vec<u8>>)]) -> Result<(), MutationError> {
        for (path, bytes) in files {
            match bytes {
                Some(bytes) => {
                    fs::write(path, bytes).map_err(|source| MutationError::Filesystem {
                        path: path.clone(),
                        source,
                    })?;
                }
                None => match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                    Err(source) => {
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source,
                        });
                    }
                },
            }
        }
        Ok(())
    }

    pub(super) fn missing_parent_directories(path: &Path) -> Vec<PathBuf> {
        let mut missing = Vec::new();
        let mut current = path.parent();
        while let Some(directory) = current {
            if directory.exists() {
                break;
            }
            missing.push(directory.to_path_buf());
            current = directory.parent();
        }
        missing
    }

    pub(super) fn restore_files_and_directories(
        files: &[(PathBuf, Option<Vec<u8>>)],
        directories: &[PathBuf],
    ) -> Result<(), MutationError> {
        Self::restore_files(files)?;
        let mut ordered_directories = directories.to_vec();
        ordered_directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        for directory in ordered_directories {
            match fs::remove_dir(&directory) {
                Ok(()) => {}
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(MutationError::Filesystem {
                        path: directory,
                        source,
                    });
                }
            }
        }
        Ok(())
    }

    pub fn reopen_file(
        &self,
        workspace_path: &str,
        destination: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::reopen_file(state, workspace_path, destination, timestamp)
        })
    }

    pub fn assign_file(
        &self,
        workspace_path: &str,
        destination: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files(&[workspace_path.to_owned()], destination, timestamp)
    }

    pub fn assign_files(
        &self,
        workspace_paths: &[String],
        destination: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_from_source(workspace_paths, destination, None, timestamp)
    }

    pub fn assign_files_from_source(
        &self,
        workspace_paths: &[String],
        destination: &str,
        source: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_with_options(&[], workspace_paths, destination, source, None, timestamp)
    }

    pub fn assign_files_with_description(
        &self,
        workspace_paths: &[String],
        destination: &str,
        description: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_with_options(
            &[],
            workspace_paths,
            destination,
            None,
            description,
            timestamp,
        )
    }

    pub fn open_and_assign_files_with_description(
        &self,
        files_to_open: &[OpenedFile],
        workspace_paths: &[String],
        destination: &str,
        description: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.assign_files_with_options(
            files_to_open,
            workspace_paths,
            destination,
            None,
            description,
            timestamp,
        )
    }

    fn assign_files_with_options(
        &self,
        files_to_open: &[OpenedFile],
        workspace_paths: &[String],
        destination: &str,
        source: Option<&str>,
        description: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        if workspace_paths.is_empty() {
            return Err(WorkspaceStoreError::Workspace(
                WorkspaceOpError::AssignRequiresFiles,
            ));
        }

        self.validate_assign_git_paths(workspace_paths)?;
        self.mutate(timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            for file in files_to_open {
                workspace_ops::open_file(state, DEFAULT_CHANGELIST, file.clone(), timestamp)?;
            }
            if let Some(source) = source {
                let selected = state
                    .changelists
                    .get(source)
                    .ok_or_else(|| WorkspaceOpError::MissingChangelist(source.to_owned()))?;
                for workspace_path in workspace_paths {
                    let normalized = normalize_workspace_path(workspace_path);
                    if !selected
                        .files
                        .iter()
                        .any(|file| normalize_workspace_path(&file.workspace_path) == normalized)
                    {
                        return Err(WorkspaceOpError::FileNotInSourceChangelist {
                            path: workspace_path.clone(),
                            source: source.to_owned(),
                        });
                    }
                }
            }
            let mut assigned_any = false;
            for workspace_path in workspace_paths {
                assigned_any |= workspace_ops::assign_file_from_source(
                    state,
                    workspace_path,
                    destination,
                    source,
                    timestamp,
                )?;
            }
            if assigned_any {
                if let Some(description) = description {
                    workspace_ops::reword_changelist(state, destination, description, timestamp)?;
                }
            }
            Ok(())
        })
    }

    fn validate_assign_git_paths(&self, paths: &[String]) -> Result<(), WorkspaceStoreError> {
        let Some(root) = &self.repository_root else {
            return Ok(());
        };
        let repository = GitRepository::discover(root)
            .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?;
        let head_paths = if repository.info().head.is_some() {
            repository
                .list_tree(
                    repository
                        .head_commit()
                        .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?,
                )
                .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?
                .into_iter()
                .map(|entry| entry.path)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let index_paths = repository
            .list_index_entries()
            .map_err(|error| WorkspaceStoreError::Git(error.to_string()))?
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>();

        let requested = paths
            .iter()
            .map(|path| {
                let relative = if Path::new(path).is_absolute() {
                    rel_repo_path(Path::new(path), root)
                } else {
                    path.replace('\\', "/")
                };
                (path.as_str(), normalize_workspace_path(&relative))
            })
            .collect::<Vec<_>>();
        let requested_set = requested
            .iter()
            .map(|(_, folded)| folded.as_str())
            .collect::<HashSet<_>>();

        let mut head_matches: HashMap<String, BTreeSet<String>> = HashMap::new();
        for candidate in &head_paths {
            let folded = normalize_workspace_path(candidate);
            if requested_set.contains(folded.as_str()) {
                head_matches
                    .entry(folded)
                    .or_default()
                    .insert(candidate.clone());
            }
        }

        let mut index_matches: HashMap<String, BTreeSet<String>> = HashMap::new();
        for candidate in &index_paths {
            let folded = normalize_workspace_path(candidate);
            if requested_set.contains(folded.as_str()) {
                index_matches
                    .entry(folded)
                    .or_default()
                    .insert(candidate.clone());
            }
        }

        for (path, folded) in &requested {
            let head_conflict = head_matches
                .get(folded)
                .is_some_and(|matches| matches.len() > 1);
            let index_conflict = index_matches
                .get(folded)
                .is_some_and(|matches| matches.len() > 1);
            if head_conflict || index_conflict {
                return Err(WorkspaceStoreError::Git(format!(
                    "multiple Git paths match '{path}'"
                )));
            }
        }
        Ok(())
    }

    pub fn assign_chunk(
        &self,
        request: ChunkAssignmentRequest<'_>,
    ) -> Result<ChunkView, WorkspaceStoreError> {
        self.assign_chunk_from_source(request, None)
    }

    pub fn assign_chunk_from_source(
        &self,
        request: ChunkAssignmentRequest<'_>,
        source: Option<&str>,
    ) -> Result<ChunkView, WorkspaceStoreError> {
        self.mutate(request.timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            if let Some(source) = source {
                Self::check_chunk_source(state, &request, source)?;
            }
            if !state.changelists.contains_key(request.changelist) {
                workspace_ops::create_changelist(state, request.changelist, "", request.timestamp)?;
            }
            workspace_ops::assign_chunk(state, request)
        })
    }

    fn check_chunk_source(
        state: &crate::sidecar::PendingState,
        request: &ChunkAssignmentRequest<'_>,
        source: &str,
    ) -> Result<(), WorkspaceOpError> {
        let selected = state
            .changelists
            .get(source)
            .ok_or_else(|| WorkspaceOpError::MissingChangelist(source.to_owned()))?;
        if !selected
            .files
            .iter()
            .any(|file| file.depot_path == request.depot_path)
        {
            return Err(WorkspaceOpError::FileNotInSourceChangelist {
                path: request.depot_path.to_owned(),
                source: source.to_owned(),
            });
        }
        let chunk = workspace_ops::chunk_for_file(
            state,
            request.depot_path,
            request.head,
            request.work,
            request.index,
            request.fallback_cl,
        )?;
        if chunk.cl != source && chunk.cl != request.fallback_cl {
            return Err(WorkspaceOpError::FileNotInSourceChangelist {
                path: request.depot_path.to_owned(),
                source: source.to_owned(),
            });
        }
        Ok(())
    }

    pub fn assign_chunks(
        &self,
        depot_path: &str,
        head: &[u8],
        work: &[u8],
        changelist: &str,
        fallback_cl: &str,
        timestamp: &str,
    ) -> Result<usize, WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            workspace_ops::assign_chunks(
                state,
                depot_path,
                head,
                work,
                changelist,
                fallback_cl,
                timestamp,
            )
        })
    }

    pub fn unassign_chunk(
        &self,
        depot_path: &str,
        head: &[u8],
        work: &[u8],
        index: usize,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.unassign_chunk_from_source(depot_path, head, work, index, None, timestamp)
    }

    pub fn unassign_chunk_from_source(
        &self,
        depot_path: &str,
        head: &[u8],
        work: &[u8],
        index: usize,
        source: Option<&str>,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            if state.ownership.is_some() || state.transition.is_some() {
                return Err(WorkspaceOpError::TypeScriptOwnershipUnsupported);
            }
            if let Some(source) = source {
                Self::check_chunk_source(
                    state,
                    &ChunkAssignmentRequest {
                        depot_path,
                        head,
                        work,
                        index,
                        changelist: crate::workspace::DEFAULT_CHANGELIST,
                        fallback_cl: crate::workspace::DEFAULT_CHANGELIST,
                        timestamp,
                    },
                    source,
                )?;
            }
            workspace_ops::unassign_chunk(state, depot_path, head, work, index, timestamp)
        })
    }

    pub fn repair_missing_workspace_opened(
        &self,
        repository: &crate::git_engine::GitRepository,
        timestamp: &str,
    ) -> Result<MissingWorkspaceOpenedRepairResult, WorkspaceStoreError> {
        self.mutate_workspace_repair(timestamp, |state| {
            crate::workspace_repair::repair_state(state, repository, timestamp)
        })
    }

    pub fn reclaim_completed_ownership_transition<F>(&self, verify: F) -> Result<String, String>
    where
        F: FnOnce(&crate::sidecar::OwnershipTransition) -> Result<(), String>,
    {
        let pending_path = self.pending_path();
        locks::run_guarded(self.lock_path(), locks::LockOptions::default(), || {
            if !pending_path.exists() {
                return Err(format!(
                    "missing pending state at {}",
                    pending_path.display()
                ));
            }
            let (mut state, _) = sidecar::read_pending(&pending_path, default_pending_state(""))
                .map_err(|error| error.to_string())?;
            let transition = state
                .transition
                .as_ref()
                .ok_or_else(|| "ownership transition changed before recovery".to_owned())?;
            verify(transition)?;
            let operation_id = transition.operation_id.clone();
            state.transition = None;
            sidecar::write_pending(&pending_path, &state).map_err(|error| error.to_string())?;
            Ok(operation_id)
        })
        .map_err(|error| error.to_string())
    }
}
