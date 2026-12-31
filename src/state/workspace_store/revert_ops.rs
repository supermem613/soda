use super::*;

struct RevertRequest<'a> {
    repo_root: &'a Path,
    paths: &'a [String],
    changelist: Option<&'a str>,
    options: PendingRevertOptions<'a>,
    timestamp: &'a str,
    provided_repository: Option<&'a GitRepository>,
}

impl WorkspaceStore {
    pub fn create_changelist(
        &self,
        name: &str,
        description: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::create_changelist(state, name, description, timestamp)
        })
    }

    pub fn delete_changelist(
        &self,
        name: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::delete_changelist(state, name)
        })
    }

    pub fn reword_changelist(
        &self,
        name: &str,
        description: &str,
        timestamp: &str,
    ) -> Result<(), WorkspaceStoreError> {
        self.mutate(timestamp, |state| {
            workspace_ops::reword_changelist(state, name, description, timestamp)
        })
    }

    pub fn revert_opened_files(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        all: bool,
        timestamp: &str,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError> {
        self.revert_opened_files_with_pending_writer(
            repo_root,
            paths,
            changelist,
            all,
            timestamp,
            sidecar::write_pending,
        )
    }

    pub(crate) fn revert_opened_files_with_repository(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        all: bool,
        timestamp: &str,
        repository: &GitRepository,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError> {
        self.revert_opened_files_with_options_and_repository(
            RevertRequest {
                repo_root,
                paths,
                changelist,
                options: PendingRevertOptions {
                    all,
                    shelved_archive: None,
                },
                timestamp,
                provided_repository: Some(repository),
            },
            sidecar::write_pending,
        )
    }

    pub(crate) fn revert_shelved_files_with_repository(
        &self,
        repo_root: &Path,
        changelist: &str,
        archive: &ShelfArchive,
        timestamp: &str,
        repository: &GitRepository,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError> {
        let _sample = crate::perf::sample("shelf:revert-files");
        self.revert_opened_files_with_options_and_repository(
            RevertRequest {
                repo_root,
                paths: &[],
                changelist: Some(changelist),
                options: PendingRevertOptions {
                    all: true,
                    shelved_archive: Some(archive),
                },
                timestamp,
                provided_repository: Some(repository),
            },
            sidecar::write_pending,
        )
    }

    pub(crate) fn revert_opened_files_with_pending_writer<F>(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        all: bool,
        timestamp: &str,
        write_pending: F,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        self.revert_opened_files_with_options(
            repo_root,
            paths,
            changelist,
            PendingRevertOptions {
                all,
                shelved_archive: None,
            },
            timestamp,
            write_pending,
        )
    }

    pub(super) fn revert_opened_files_with_options<F>(
        &self,
        repo_root: &Path,
        paths: &[String],
        changelist: Option<&str>,
        options: PendingRevertOptions<'_>,
        timestamp: &str,
        write_pending: F,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        self.revert_opened_files_with_options_and_repository(
            RevertRequest {
                repo_root,
                paths,
                changelist,
                options,
                timestamp,
                provided_repository: None,
            },
            write_pending,
        )
    }

    fn revert_opened_files_with_options_and_repository<F>(
        &self,
        request: RevertRequest<'_>,
        write_pending: F,
    ) -> Result<Vec<workspace_ops::RevertResult>, WorkspaceStoreError>
    where
        F: FnOnce(&Path, &PendingState) -> Result<(), SidecarError>,
    {
        let _sample = crate::perf::sample("revert:restore-files");
        let RevertRequest {
            repo_root,
            paths,
            changelist,
            options,
            timestamp,
            provided_repository,
        } = request;
        let pending_path = self.pending_path();
        let lock_path = self.lock_path();
        let fallback = default_pending_state(timestamp);
        let repo_root = repo_root.to_path_buf();
        map_guarded(locks::run_guarded(
            lock_path,
            locks::LockOptions::default(),
            || {
                let (mut state, _) = sidecar::read_pending(&pending_path, fallback)
                    .map_err(MutationError::Sidecar)?;
                if state.transition.is_some() {
                    return Err(MutationError::Reconcile(
                        "unsupported pending ownership transition for native revert".to_owned(),
                    ));
                }
                if let Some(ownership) = &state.ownership {
                    for (path, checkpoint) in ownership {
                        match checkpoint {
                            sidecar::OwnershipCheckpoint::UnresolvedFile(_) => {
                                return Err(MutationError::Reconcile(format!(
                                    "unsupported unresolved-file checkpoint for {path}"
                                )));
                            }
                            sidecar::OwnershipCheckpoint::Text(text)
                                if text.regions.iter().any(|region| {
                                    matches!(region, sidecar::OwnershipRegion::Unresolved { .. })
                                }) =>
                            {
                                return Err(MutationError::Reconcile(format!(
                                    "unsupported unresolved text region for {path}"
                                )));
                            }
                            sidecar::OwnershipCheckpoint::Text(_) => {}
                        }
                    }
                }
                let targets =
                    workspace_ops::select_revert_targets(&state, paths, changelist, options.all)
                        .map_err(MutationError::Workspace)?;
                let mut archived_records =
                    std::collections::BTreeMap::<String, &ShelfFileRecord>::new();
                if let Some(archive) = options.shelved_archive {
                    for record in archive.opened_files() {
                        if archived_records
                            .insert(normalize_workspace_path(&record.depot_path), record)
                            .is_some()
                        {
                            return Err(MutationError::Reconcile(format!(
                                "shelf archive contains duplicate depot path '{}'.",
                                record.depot_path
                            )));
                        }
                    }
                    if archived_records.len() != targets.len() {
                        return Err(MutationError::Reconcile(format!(
                            "selected files changed since shelf publication: archive contains {} \
                             paths but {} files were selected.",
                            archived_records.len(),
                            targets.len()
                        )));
                    }
                }
                let needs_repository = targets.iter().any(|target| {
                    matches!(target.file.action.as_str(), "edit" | "delete" | "move")
                });
                let owned_repository = if needs_repository && provided_repository.is_none() {
                    Some(
                        GitRepository::discover(&repo_root)
                            .map_err(|error| MutationError::Git(error.to_string()))?,
                    )
                } else {
                    None
                };
                let repository = if needs_repository {
                    provided_repository.or(owned_repository.as_ref())
                } else {
                    None
                };
                let mut phases = crate::perf::Steps::start("revert:read-files");
                crate::perf::event("revert:files", targets.len());
                let mut checkout_session = repository
                    .map(GitRepository::checkout_worktree_form_session)
                    .transpose()
                    .map_err(|error| MutationError::Git(error.to_string()))?;
                let mut original_files = std::collections::BTreeMap::new();
                for target in &targets {
                    if target.file.action == crate::workspace::UNTRACK_ACTION {
                        if options.shelved_archive.is_some() {
                            return Err(MutationError::Reconcile(format!(
                                "{} - keep-local removals (untrack) cannot be shelved or reverted with a shelf",
                                target.file.depot_path
                            )));
                        }
                        continue;
                    }
                    let archived_record = if options.shelved_archive.is_some() {
                        let record = archived_records
                            .get(&normalize_workspace_path(&target.file.depot_path))
                            .copied()
                            .ok_or_else(|| {
                                MutationError::Reconcile(format!(
                                    "opened file {} changed since shelf publication: no matching \
                                     archived path.",
                                    target.file.depot_path
                                ))
                            })?;
                        let action = match &record.moved_from {
                            Some(_) => "move",
                            None => record.action.as_str(),
                        };
                        if action != target.file.action {
                            return Err(MutationError::Reconcile(format!(
                                "opened file {} changed since shelf publication: selected action \
                                 '{}' does not match archived action '{}'.",
                                target.file.depot_path, target.file.action, action
                            )));
                        }
                        Some(record)
                    } else {
                        None
                    };
                    let path = repo_root.join(&target.file.workspace_path);
                    let recorded_path = Path::new(&target.file.workspace_path);
                    let repository_path = if recorded_path.is_absolute() {
                        rel_repo_path(recorded_path, &repo_root)
                    } else {
                        target.file.workspace_path.replace('\\', "/")
                    };
                    if target.file.action == "delete" {
                        let repository = repository.ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked delete without a repository.".to_owned(),
                            )
                        })?;
                        let recorded_mode = repository
                            .read_head_file_mode(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {} file mode: {error}",
                                    target.file.workspace_path
                                ))
                            })?;
                        if recorded_mode != GitFileMode::Regular {
                            return Err(MutationError::Git(format!(
                                "could not restore {}: recorded Git file mode \
                                 {recorded_mode:?} is unsupported; revert supports only \
                                 regular files.",
                                target.file.workspace_path
                            )));
                        }
                        let worktree_mode = repository
                            .read_worktree_file_mode(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not inspect {} before revert: {error}",
                                    target.file.workspace_path
                                ))
                            })?;
                        if matches!(
                            worktree_mode,
                            GitFileMode::Executable | GitFileMode::Symlink | GitFileMode::Directory
                        ) {
                            return Err(MutationError::Git(format!(
                                "could not restore {}: current workspace file type \
                                 {worktree_mode:?} is unsupported.",
                                target.file.workspace_path
                            )));
                        }
                    }
                    let before = match fs::read(&path) {
                        Ok(bytes) => Some(bytes),
                        Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                        Err(source) => {
                            return Err(MutationError::Filesystem {
                                path: path.clone(),
                                source,
                            });
                        }
                    };
                    if let Some(record) = archived_record {
                        let matches_published = if target.file.action == "edit"
                            && target.file.file_type == "text"
                        {
                            let assignments = state
                                .chunk_ownership
                                .as_ref()
                                .and_then(|ownership| ownership.get(&target.file.depot_path))
                                .cloned()
                                .unwrap_or_default();
                            if assignments.is_empty() {
                                record.changed.as_deref() == before.as_deref()
                            } else {
                                let repository = repository.as_ref().ok_or_else(|| {
                                    MutationError::Git(
                                        "could not verify chunked shelf edit without a repository."
                                            .to_owned(),
                                    )
                                })?;
                                let head = repository
                                    .read_head_worktree_form(&repository_path)
                                    .map_err(|error| {
                                        MutationError::Git(format!(
                                            "could not verify HEAD for chunked shelf edit of {}: {error}",
                                            target.file.workspace_path
                                        ))
                                    })?
                                    .ok_or_else(|| {
                                        MutationError::Git(format!(
                                            "could not verify {}: HEAD has no file content.",
                                            target.file.workspace_path
                                        ))
                                    })?;
                                let selected = crate::chunks::materialize_with_ownership(
                                    &head,
                                    before.as_deref().unwrap_or_default(),
                                    &assignments,
                                    &target.changelist,
                                    DEFAULT_CHANGELIST,
                                );
                                record.changed.as_deref() == Some(selected.as_slice())
                            }
                        } else {
                            record.changed.as_deref() == before.as_deref()
                        };
                        if !matches_published {
                            return Err(MutationError::Reconcile(format!(
                                "opened file {} changed since shelf publication: current bytes \
                                 do not match the published archive.",
                                target.file.depot_path
                            )));
                        }
                    }
                    if target.file.action == "add" && before.is_none() {
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        });
                    }
                    if target.file.action == "edit" && before.is_none() {
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        });
                    }
                    original_files.entry(path).or_insert(before);
                    if target.file.action == "move" {
                        if let Some(moved_from) = target.file.moved_from.as_deref() {
                            let old_path = repo_root.join(moved_from);
                            if let std::collections::btree_map::Entry::Vacant(entry) =
                                original_files.entry(old_path)
                            {
                                let old_before = match fs::read(entry.key()) {
                                    Ok(bytes) => Some(bytes),
                                    Err(source) if source.kind() == io::ErrorKind::NotFound => None,
                                    Err(source) => {
                                        return Err(MutationError::Filesystem {
                                            path: entry.key().clone(),
                                            source,
                                        });
                                    }
                                };
                                entry.insert(old_before);
                            }
                        }
                    }
                }

                phases.next("revert:read-saved-content");
                let mut planned_state = state.clone();
                let mut planned_files = std::collections::BTreeMap::new();
                let mut extra_planned_files =
                    std::collections::BTreeMap::<PathBuf, Option<Vec<u8>>>::new();
                for target in &targets {
                    if target.file.action == crate::workspace::UNTRACK_ACTION {
                        continue;
                    }
                    let path = repo_root.join(&target.file.workspace_path);
                    let recorded_path = Path::new(&target.file.workspace_path);
                    let repository_path = if recorded_path.is_absolute() {
                        rel_repo_path(recorded_path, &repo_root)
                    } else {
                        target.file.workspace_path.replace('\\', "/")
                    };
                    let current = planned_files
                        .get(&path)
                        .or_else(|| original_files.get(&path))
                        .and_then(Option::as_deref);
                    let typed_checkpoint = planned_state
                        .ownership
                        .as_ref()
                        .and_then(|ownership| ownership.get(&target.file.depot_path));
                    let replacement = if target.file.action == "move" {
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked move without a repository.".to_owned(),
                            )
                        })?;
                        let moved_from = target.file.moved_from.as_deref().ok_or_else(|| {
                            MutationError::Git(format!(
                                "could not restore {}: moved file is missing movedFrom metadata.",
                                target.file.workspace_path
                            ))
                        })?;
                        let old_repo_path = {
                            let p = Path::new(moved_from);
                            if p.is_absolute() {
                                rel_repo_path(p, &repo_root)
                            } else {
                                moved_from.replace('\\', "/")
                            }
                        };
                        let old_bytes = repository
                            .read_head_worktree_form(&old_repo_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {moved_from} from HEAD: {error}"
                                ))
                            })?
                            .ok_or_else(|| {
                                MutationError::Git(format!(
                                    "could not restore {moved_from}: HEAD has no file content."
                                ))
                            })?;
                        if let Some(ownership) = planned_state.ownership.as_mut() {
                            ownership.remove(&target.file.depot_path);
                            if ownership.is_empty() {
                                planned_state.ownership = None;
                            }
                        }
                        if let Some(ownership) = planned_state.chunk_ownership.as_mut() {
                            drop_assignments(
                                ownership,
                                &target.file.depot_path,
                                &target.changelist,
                            );
                            if ownership.is_empty() {
                                planned_state.chunk_ownership = None;
                            }
                        }
                        let old_disk_path = repo_root.join(moved_from);
                        extra_planned_files.insert(old_disk_path, Some(old_bytes));
                        // If the move overwrote an existing tracked destination via `-f`,
                        // restore that destination from HEAD; otherwise remove it.
                        // On case-sensitive repos `Foo.txt` and `foo.txt` are distinct files,
                        // while on case-insensitive repos both ASCII and Unicode case-only
                        // renames share one physical directory slot.
                        let ignore_case = repository
                            .native_repository()
                            .config()
                            .ok()
                            .and_then(|config| config.get_bool("core.ignorecase").ok())
                            .unwrap_or(cfg!(any(windows, target_os = "macos")));
                        if move_revert_destination_is_distinct(
                            &repository_path,
                            &old_repo_path,
                            ignore_case,
                        ) {
                            repository
                                .read_head_worktree_form(&repository_path)
                                .map_err(|error| {
                                    MutationError::Git(format!(
                                        "could not inspect destination {} in HEAD: {error}",
                                        target.file.workspace_path
                                    ))
                                })?
                        } else {
                            None
                        }
                    } else if let Some(checkpoint) = typed_checkpoint {
                        if target.file.action != "edit" || target.file.file_type != "text" {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed ownership regions for {}: native revert requires a text edit",
                                target.file.depot_path
                            )));
                        }
                        if options.shelved_archive.is_some() {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: shelf cleanup cannot preserve ownership checkpoints",
                                target.file.depot_path
                            )));
                        }
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore typed text regions without a repository."
                                    .to_owned(),
                            )
                        })?;
                        let head = repository
                            .read_head_worktree_form(&repository_path)
                            .map_err(|error| MutationError::Git(error.to_string()))?
                            .ok_or_else(|| {
                                MutationError::Reconcile(format!(
                                    "unsupported typed text regions for {}: HEAD has no file content",
                                    target.file.depot_path
                                ))
                            })?;
                        let current = current.ok_or_else(|| MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        })?;
                        let regions = crate::chunks::resolve_typed_ownership_regions(
                            checkpoint, &head, current,
                        )
                        .map_err(|error| {
                            MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: {error}",
                                target.file.depot_path
                            ))
                        })?;
                        if regions.iter().any(|region| {
                            matches!(region, crate::chunks::Region::Edit { cl, .. } if cl != &target.changelist)
                        }) {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: native revert cannot yet rewrite a checkpoint with edits owned by another changelist",
                                target.file.depot_path
                            )));
                        }
                        if planned_state.changelists.iter().any(|(name, changelist)| {
                            name != &target.changelist
                                && changelist.files.iter().any(|file| {
                                    normalize_workspace_path(&file.depot_path)
                                        == normalize_workspace_path(&target.file.depot_path)
                                })
                        }) {
                            return Err(MutationError::Reconcile(format!(
                                "unsupported typed text regions for {}: native revert cannot yet consume a checkpoint opened by another changelist",
                                target.file.depot_path
                            )));
                        }
                        let replacement = crate::chunks::materialize_excluding_cl_blob(
                            &regions,
                            &target.changelist,
                        );
                        if let Some(ownership) = planned_state.ownership.as_mut() {
                            ownership.remove(&target.file.depot_path);
                            if ownership.is_empty() {
                                planned_state.ownership = None;
                            }
                        }
                        Some(replacement)
                    } else if target.file.action == "add" {
                        None
                    } else if target.file.action == "edit"
                        && target.file.file_type == "text"
                        && planned_state
                            .chunk_ownership
                            .as_ref()
                            .and_then(|ownership| ownership.get(&target.file.depot_path))
                            .is_some_and(|assignments| !assignments.is_empty())
                    {
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore chunked edit without a repository.".to_owned(),
                            )
                        })?;
                        let head = repository
                            .read_head_worktree_form(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not read HEAD for chunked revert of {}: {error}",
                                    target.file.workspace_path
                                ))
                            })?
                            .ok_or_else(|| {
                                MutationError::Git(format!(
                                    "could not restore {}: HEAD has no file content.",
                                    target.file.workspace_path
                                ))
                            })?;
                        let current = current.ok_or_else(|| MutationError::Filesystem {
                            path: path.clone(),
                            source: io::Error::new(
                                io::ErrorKind::NotFound,
                                "workspace file does not exist",
                            ),
                        })?;
                        let assignments = planned_state
                            .chunk_ownership
                            .as_ref()
                            .and_then(|ownership| ownership.get(&target.file.depot_path))
                            .cloned()
                            .unwrap_or_default();
                        let replacement = crate::chunks::materialize_excluding_changelist_strict(
                            &head,
                            current,
                            &assignments,
                            &target.changelist,
                            DEFAULT_CHANGELIST,
                        )
                        .map_err(|unresolved_chunks| {
                            MutationError::Reconcile(format!(
                                "cannot safely revert {} for changelist '{}': chunk ownership is unresolved ({unresolved_chunks} unmatched chunk(s)); inspect `sd chunks` and re-assign with `sd chunk` before reverting",
                                target.file.workspace_path, target.changelist
                            ))
                        })?;
                        let assignments_empty =
                            if let Some(ownership) = planned_state.chunk_ownership.as_mut() {
                                drop_assignments(
                                    ownership,
                                    &target.file.depot_path,
                                    &target.changelist,
                                );
                                ownership.is_empty()
                            } else {
                                false
                            };
                        if assignments_empty {
                            planned_state.chunk_ownership = None;
                        }
                        Some(replacement)
                    } else if matches!(target.file.action.as_str(), "edit" | "delete")
                        && matches!(target.file.have_rev.as_str(), "head" | "rewind")
                    {
                        // WHY: Applied packs, and rewinds from versions up to 1.26.1, record a
                        // name for the HEAD content instead of a blob ID.
                        let repository = repository.as_ref().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked edit without a repository.".to_owned(),
                            )
                        })?;
                        let replacement = repository
                            .read_head_worktree_form(&repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {} from HEAD: {error}",
                                    target.file.workspace_path
                                ))
                            })?
                            .ok_or_else(|| {
                                MutationError::Git(format!(
                                    "could not restore {}: HEAD has no file content.",
                                    target.file.workspace_path
                                ))
                            })?;
                        Some(replacement)
                    } else if target.file.action == "edit" || target.file.action == "delete" {
                        let revision = target.file.have_rev.parse::<git2::Oid>().map_err(|_| {
                            MutationError::Git(format!(
                                "could not restore {}: invalid recorded revision '{}'.",
                                target.file.workspace_path, target.file.have_rev
                            ))
                        })?;
                        let session = checkout_session.as_mut().ok_or_else(|| {
                            MutationError::Git(
                                "could not restore tracked edit without a repository.".to_owned(),
                            )
                        })?;
                        let replacement = session
                            .read_blob_worktree_form(revision, &repository_path)
                            .map_err(|error| {
                                MutationError::Git(format!(
                                    "could not restore {} from recorded revision {}: {error}",
                                    target.file.workspace_path, target.file.have_rev
                                ))
                            })?;
                        Some(replacement)
                    } else {
                        return Err(MutationError::Git(format!(
                            "cannot revert unsupported action '{}' for {}.",
                            target.file.action, target.file.workspace_path
                        )));
                    };
                    planned_files.insert(path, replacement);
                }

                let mut result_indices = std::collections::BTreeMap::<PathBuf, Vec<usize>>::new();
                let mut results = Vec::with_capacity(targets.len());
                for target in targets.iter().cloned() {
                    let is_untrack = target.file.action == crate::workspace::UNTRACK_ACTION;
                    let path = repo_root.join(&target.file.workspace_path);
                    let index = results.len();
                    if !is_untrack {
                        result_indices.entry(path.clone()).or_default().push(index);
                    }
                    results.push(workspace_ops::RevertResult {
                        target,
                        replacement: None,
                    });
                }
                for (path, indices) in &result_indices {
                    let mut replacement = planned_files.remove(path).ok_or_else(|| {
                        MutationError::Git(format!(
                            "could not determine planned replacement for {}.",
                            results[indices[0]].target.file.workspace_path
                        ))
                    })?;
                    let last_index = indices.len() - 1;
                    for (position, index) in indices.iter().copied().enumerate() {
                        results[index].replacement = if position == last_index {
                            replacement.take()
                        } else {
                            replacement.clone()
                        };
                    }
                }
                let original_files = original_files.into_iter().collect::<Vec<_>>();
                let mut final_disk_ops =
                    std::collections::BTreeMap::<PathBuf, Option<Vec<u8>>>::new();
                let mut prune_empty_parents_for = std::collections::BTreeSet::<PathBuf>::new();
                for (path, indices) in &result_indices {
                    if let Some(&first_index) = indices.first() {
                        final_disk_ops
                            .insert(path.clone(), results[first_index].replacement.clone());
                        if results[first_index].replacement.is_none()
                            && results[first_index].target.file.action == "move"
                        {
                            prune_empty_parents_for.insert(path.clone());
                        }
                    }
                }
                for (path, bytes) in extra_planned_files {
                    final_disk_ops.insert(path, bytes);
                }
                phases.next("revert:write-files");
                let rollback_files = original_files;
                let mut created_directories = Vec::new();
                // Remove deleted paths before writing restored paths so case-only renames
                // on case-insensitive filesystems restore the exact original casing.
                for (path, replacement) in &final_disk_ops {
                    if replacement.is_some() {
                        continue;
                    }
                    let result = match fs::remove_file(path) {
                        Ok(()) => {
                            if prune_empty_parents_for.contains(path) {
                                let mut current_dir = path.parent();
                                while let Some(dir) = current_dir {
                                    if dir == repo_root.as_path() || !dir.starts_with(&repo_root) {
                                        break;
                                    }
                                    if fs::remove_dir(dir).is_err() {
                                        break;
                                    }
                                    current_dir = dir.parent();
                                }
                            }
                            Ok(())
                        }
                        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
                        Err(source) => Err(source),
                    };
                    if let Err(source) = result {
                        Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source,
                        });
                    }
                }
                for (path, replacement) in &final_disk_ops {
                    let Some(bytes) = replacement else {
                        continue;
                    };
                    created_directories.extend(Self::missing_parent_directories(path));
                    let result = path
                        .parent()
                        .map(fs::create_dir_all)
                        .transpose()
                        .and_then(|_| fs::write(path, bytes));
                    if let Err(source) = result {
                        Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                        return Err(MutationError::Filesystem {
                            path: path.clone(),
                            source,
                        });
                    }
                }
                state.ownership = planned_state.ownership;
                if let Err(error) =
                    workspace_ops::remove_reverted_files(&mut state, &targets, timestamp)
                {
                    Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                    return Err(MutationError::Workspace(error));
                }
                if let Err(error) = write_pending(&pending_path, &state) {
                    Self::restore_files_and_directories(&rollback_files, &created_directories)?;
                    return Err(MutationError::Sidecar(error));
                }
                phases.next("revert:update-index");
                if let Some(repository) = repository {
                    // The files are correct already, so a failure here must not fail the revert.
                    let _ = update_index_stats(repository, &repo_root, &final_disk_ops);
                }
                Ok(results)
            },
        ))
    }
}

/// Records the size and time of the restored files. Without this, every status reads them again.
fn update_index_stats(
    repository: &GitRepository,
    repo_root: &Path,
    files: &std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>,
) -> Result<(), crate::git_engine::GitRepositoryError> {
    let mut stats = repository.rewritten_index_stats()?;
    for (path, bytes) in files {
        if let (Some(bytes), Ok(metadata)) = (bytes, fs::metadata(path)) {
            stats.add(&rel_repo_path(path, repo_root), bytes, &metadata);
        }
    }
    stats.write()
}
