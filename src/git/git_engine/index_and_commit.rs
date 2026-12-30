use super::*;

pub(crate) struct CandidateTree<'a> {
    pub(crate) id: Oid,
    scratch: Option<Repository>,
    destination: &'a Repository,
    files: &'a [GitCommitFile],
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

impl CandidateTree<'_> {
    pub(crate) fn persist(self) -> Result<Oid, git2::Error> {
        let Some(scratch) = self.scratch else {
            return Ok(self.id);
        };
        let mut phases = crate::perf::Steps::start("git:select-objects");
        let odb = self.destination.odb()?;
        let tree = scratch.find_tree(self.id)?;
        let mut pack = scratch.packbuilder()?;
        let mut paths = BTreeSet::new();
        for file in self.files {
            let path = match file {
                GitCommitFile::Upsert { path, .. } | GitCommitFile::Delete { path } => path,
            };
            // Only the selected entries and their ancestors can be new. A deletion
            // can also remove the last file in one or more parent directories.
            for path in path.ancestors() {
                if !paths.insert(path) {
                    break;
                }
                let id = if path.as_os_str().is_empty() {
                    self.id
                } else {
                    match tree.get_path(path) {
                        Ok(entry) => entry.id(),
                        Err(error)
                            if error.code() == ErrorCode::NotFound
                                && matches!(file, GitCommitFile::Delete { .. }) =>
                        {
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                };
                if !odb.exists_ext(id, git2::OdbLookupFlags::NO_REFRESH) {
                    pack.insert_object(id, None)?;
                }
            }
        }
        if pack.object_count() != 0 {
            // Zero lets libgit2 use one delta thread per processor.
            pack.set_threads(0);
            phases.next("git:pack-objects");
            let mut writer = odb.packwriter()?;
            pack.foreach(|bytes| writer.write_all(bytes).is_ok())?;
            phases.next("git:index-pack");
            writer.commit()?;
        }
        Ok(self.id)
    }
}

impl GitRepository {
    /// Probes regular tracked worktree files against `commit` and the index without running
    /// full `libgit2` status. For each path that can be decided directly, `on_result` receives:
    /// - `None` when the file is cleanly unmodified,
    /// - `Some((head_blob_oid, Some(file_type)))` when modified in the worktree, or
    /// - `Some((head_blob_oid, None))` when deleted in the worktree.
    ///
    /// Paths requiring full status inspection (untracked, staged, conflicted, non-regular, or
    /// filter errors) are skipped so the caller falls back to `status_file`.
    pub(crate) fn probe_tracked_regular_worktree_statuses(
        &self,
        commit: Oid,
        paths: &[&str],
        mut on_result: impl FnMut(usize, Option<(Oid, Option<crate::workspace::WorkspaceFileType>)>),
    ) -> Result<(), GitRepositoryError> {
        if paths.is_empty() {
            return Ok(());
        }
        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if index.has_conflicts() {
            return Ok(());
        }
        let filemode_enabled = self.core_filemode_enabled()?;
        let mut clean_session = trees_and_blobs::WorktreeCleanSession::new_read_only(self);

        let mut candidates = Vec::new();
        for (position, &path) in paths.iter().enumerate() {
            let path_ref = Path::new(path);
            let Ok(entry) = tree.get_path(path_ref) else {
                continue;
            };
            if entry.kind() != Some(git2::ObjectType::Blob)
                || !matches!(entry.filemode(), 0o100644 | 0o100755)
            {
                continue;
            }
            let Some(index_entry) = index.get_path(path_ref, 0) else {
                continue;
            };
            if index_entry.id != entry.id() || (index_entry.mode as i32) != entry.filemode() {
                continue;
            }

            candidates.push((position, path_ref, entry, worktree.join(path_ref)));
        }

        let paths_to_read = candidates
            .iter()
            .map(|(_, _, _, worktree_path)| worktree_path.as_path())
            .collect::<Vec<_>>();
        // The batch bounds how many file bodies are in memory at one time.
        const READ_BATCH_FILES: usize = 256;
        let reads = paths_to_read.chunks(READ_BATCH_FILES).flat_map(|batch| {
            crate::parallel::map_ordered(batch, |path| {
                let metadata = std::fs::symlink_metadata(path)?;
                let bytes = if metadata.file_type().is_file() {
                    Some(std::fs::read(path)?)
                } else {
                    None
                };
                Ok::<_, std::io::Error>((is_executable(&metadata), bytes))
            })
        });
        for ((position, path_ref, entry, worktree_path), read) in candidates.iter().zip(reads) {
            let position = *position;
            let path_ref = *path_ref;
            let (worktree_executable, bytes) = match read {
                Ok((executable, Some(bytes))) => (executable, bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    on_result(position, Some((entry.id(), None)));
                    continue;
                }
                Ok((_, None)) | Err(_) => continue,
            };
            if filemode_enabled && worktree_executable != (entry.filemode() == 0o100755) {
                on_result(
                    position,
                    Some((
                        entry.id(),
                        Some(crate::workspace::classify_workspace_bytes(
                            worktree_path,
                            &bytes,
                        )),
                    )),
                );
                continue;
            }
            if clean_session
                .has_custom_filter_or_encoding(path_ref)
                .unwrap_or(true)
            {
                continue;
            }
            let Ok(cleaned) = clean_session.clean_worktree_form(path_ref, &bytes) else {
                continue;
            };
            let Ok(blob_oid) = git2::Oid::hash_object(git2::ObjectType::Blob, &cleaned) else {
                continue;
            };
            if blob_oid != entry.id() {
                on_result(
                    position,
                    Some((
                        entry.id(),
                        Some(crate::workspace::classify_workspace_bytes(
                            worktree_path,
                            &bytes,
                        )),
                    )),
                );
            } else {
                on_result(position, None);
            }
        }
        clean_session.finish()?;
        Ok(())
    }

    pub fn list_index_entries(&self) -> Result<Vec<GitIndexEntry>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut entries = index
            .iter()
            .map(|entry| {
                let path = std::str::from_utf8(&entry.path)
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                Ok(GitIndexEntry {
                    path,
                    oid: entry.id,
                    mode: entry.mode as i32,
                    stage: ((entry.flags >> 12) & 0x3) as i32,
                })
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        entries.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.stage.cmp(&right.stage))
        });
        Ok(entries)
    }

    pub(crate) fn conflicted_index_paths(&self) -> Result<Vec<String>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if !index.has_conflicts() {
            return Ok(Vec::new());
        }
        let mut entries = index
            .iter()
            .filter_map(|entry| {
                let stage = ((entry.flags >> 12) & 0x3) as i32;
                if !(1..=3).contains(&stage) {
                    return None;
                }
                Some(
                    std::str::from_utf8(&entry.path)
                        .map(|path| (path.to_owned(), stage))
                        .map_err(|_| GitRepositoryError::NonUtf8Path),
                )
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        entries.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        Ok(entries.into_iter().map(|(path, _)| path).collect())
    }

    pub fn read_tree(&self, tree: Oid) -> Result<(), GitRepositoryError> {
        let tree = self
            ._repository
            .find_tree(tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn rebuild_corrupt_index_from_head(&self) -> Result<(), GitRepositoryError> {
        let Some(head) = self.info.head.as_deref() else {
            return Err(GitRepositoryError::Index(GitErrorDetails {
                code: "index-rebuild".to_owned(),
                message: "cannot rebuild the index without HEAD".to_owned(),
            }));
        };
        let head = Oid::from_str(head).map_err(|_| {
            GitRepositoryError::Index(GitErrorDetails {
                code: "index-rebuild".to_owned(),
                message: "repository HEAD is not a valid commit id".to_owned(),
            })
        })?;
        let tree = self.commit_tree_id(head)?;
        let index_path = self.info.git_dir.join("index");
        if let Err(error) = std::fs::remove_file(&index_path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(GitRepositoryError::Index(GitErrorDetails {
                    code: "index-rebuild".to_owned(),
                    message: format!("could not remove corrupt git index: {error}"),
                }));
            }
        }
        self.read_tree(tree)?;
        self.list_index_entries().map_err(|_| {
            GitRepositoryError::Index(GitErrorDetails {
                code: "index-rebuild".to_owned(),
                message: "git index rebuild left the index unreadable".to_owned(),
            })
        })?;
        Ok(())
    }

    pub fn write_tree(&self) -> Result<Oid, GitRepositoryError> {
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write_tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn write_tree_with_index_paths(
        &self,
        base: Oid,
        paths: &[String],
    ) -> Result<Oid, GitRepositoryError> {
        if paths.is_empty() {
            return Ok(base);
        }
        let tree = self
            ._repository
            .find_tree(base)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut updates: BTreeMap<String, Option<(Oid, u32)>> = BTreeMap::new();
        for path_str in paths {
            let path = Path::new(path_str);
            validate_repository_relative_path(path)?;
            let value = index.get_path(path, 0).map(|entry| (entry.id, entry.mode));
            updates.insert(path_str.clone(), value);
        }
        let has_ancestor_overlap =
            updates
                .keys()
                .zip(updates.keys().skip(1))
                .any(|(prev, next)| {
                    next.starts_with(prev.as_str())
                        && next.as_bytes().get(prev.len()) == Some(&b'/')
                });
        if updates.len() <= 256 && !has_ancestor_overlap {
            let patch_entries: Vec<(&str, Option<(Oid, u32)>)> = updates
                .iter()
                .map(|(path, entry)| (path.as_str(), *entry))
                .collect();
            return patch_tree_with_entries(&self._repository, Some(&tree), &patch_entries);
        }
        let mut projected =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        projected
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for path in paths {
            let path = Path::new(path);
            if let Some(entry) = index.get_path(path, 0) {
                projected
                    .add(&entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            } else if projected.get_path(path, 0).is_some() {
                projected
                    .remove_path(path)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }
        projected
            .write_tree_to(&self._repository)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn advance_unchanged_index_paths(
        &self,
        previous: Oid,
        next: Oid,
        excluded: &[String],
    ) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:write-index");
        if previous == next {
            return Ok(());
        }
        let previous_tree = self
            ._repository
            .find_tree(previous)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let next_tree = self
            ._repository
            .find_tree(next)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut tree_diff_opts = git2::DiffOptions::new();
        tree_diff_opts
            .include_typechange(true)
            .include_typechange_trees(false)
            .disable_pathspec_match(true);
        let tree_diff = self
            ._repository
            .diff_tree_to_tree(
                Some(&previous_tree),
                Some(&next_tree),
                Some(&mut tree_diff_opts),
            )
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if tree_diff.deltas().len() == 0 {
            return Ok(());
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if index.has_conflicts() {
            return self.advance_unchanged_index_paths_full(previous, next, excluded);
        }
        let mut idx_diff_opts = git2::DiffOptions::new();
        idx_diff_opts
            .include_typechange(true)
            .include_typechange_trees(false)
            .ignore_filemode(false)
            .disable_pathspec_match(true);
        let idx_diff = self
            ._repository
            .diff_tree_to_index(Some(&previous_tree), Some(&index), Some(&mut idx_diff_opts))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut protected: BTreeMap<Vec<u8>, Option<(Oid, u32)>> = BTreeMap::new();
        for delta in idx_diff.deltas() {
            let Some(path_bytes) = delta
                .new_file()
                .path_bytes()
                .or_else(|| delta.old_file().path_bytes())
            else {
                continue;
            };
            let Ok(path_str) = std::str::from_utf8(path_bytes) else {
                return self.advance_unchanged_index_paths_full(previous, next, excluded);
            };
            let staged = index
                .get_path(Path::new(path_str), 0)
                .map(|entry| (entry.id, entry.mode));
            protected.insert(path_bytes.to_vec(), staged);
        }
        for excluded_path in excluded {
            let staged = index
                .get_path(Path::new(excluded_path), 0)
                .map(|entry| (entry.id, entry.mode));
            protected.insert(excluded_path.as_bytes().to_vec(), staged);
        }

        let mut deletes: Vec<String> = Vec::new();
        let mut adds: Vec<git2::IndexEntry> = Vec::new();
        for delta in tree_diff.deltas() {
            let new_file = delta.new_file();
            let old_file = delta.old_file();
            let Some(path_bytes) = new_file.path_bytes().or_else(|| old_file.path_bytes()) else {
                continue;
            };
            if protected.contains_key(path_bytes) {
                continue;
            }
            let Ok(path_str) = std::str::from_utf8(path_bytes) else {
                return self.advance_unchanged_index_paths_full(previous, next, excluded);
            };
            let new_oid = new_file.id();
            let new_mode = u32::from(new_file.mode());
            if delta.status() == git2::Delta::Deleted || new_oid.is_zero() || new_mode == 0 {
                if index.get_path(Path::new(path_str), 0).is_some() {
                    deletes.push(path_str.to_owned());
                }
            } else {
                let staged = index
                    .get_path(Path::new(path_str), 0)
                    .map(|entry| (entry.id, entry.mode));
                if staged == Some((new_oid, new_mode)) {
                    continue;
                }
                adds.push(git2::IndexEntry {
                    ctime: git2::IndexTime::new(0, 0),
                    mtime: git2::IndexTime::new(0, 0),
                    dev: 0,
                    ino: 0,
                    mode: new_mode,
                    uid: 0,
                    gid: 0,
                    file_size: 0,
                    id: new_oid,
                    flags: 0,
                    flags_extended: 0,
                    path: path_bytes.to_vec(),
                });
            }
        }
        if deletes.is_empty() && adds.is_empty() {
            return Ok(());
        }
        for path in &deletes {
            index
                .remove_path(Path::new(path))
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        for entry in &adds {
            index
                .add(entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        for (path_bytes, expected) in &protected {
            let Ok(path_str) = std::str::from_utf8(path_bytes) else {
                return self.advance_unchanged_index_paths_full(previous, next, excluded);
            };
            let actual = index
                .get_path(Path::new(path_str), 0)
                .map(|entry| (entry.id, entry.mode));
            if actual != *expected {
                return Err(index_input_error(
                    "automatic merge paths overlap staged changes; preserve the index and resolve the overlap before retrying",
                ));
            }
        }
        self.write_advanced_index(&mut index, adds.iter())
    }

    fn advance_unchanged_index_paths_full(
        &self,
        previous: Oid,
        next: Oid,
        excluded: &[String],
    ) -> Result<(), GitRepositoryError> {
        let read_index = |tree| -> Result<_, GitRepositoryError> {
            let tree = self
                ._repository
                .find_tree(tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let mut index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .read_tree(&tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            Ok(index
                .iter()
                .map(|entry| (entry.path.clone(), entry))
                .collect::<BTreeMap<_, _>>())
        };
        let previous = read_index(previous)?;
        let next = read_index(next)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let original = index
            .iter()
            .map(|entry| (entry.path, (entry.id, entry.mode)))
            .collect::<BTreeMap<_, _>>();
        let paths = previous
            .keys()
            .chain(next.keys())
            .chain(original.keys())
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut protected = BTreeMap::new();
        let mut adds = Vec::new();
        for path in paths {
            let before = previous.get(&path).map(|entry| (entry.id, entry.mode));
            let staged = original.get(&path).copied();
            if staged != before || excluded.iter().any(|entry| entry.as_bytes() == path) {
                protected.insert(path, staged);
                continue;
            }
            if staged == next.get(&path).map(|entry| (entry.id, entry.mode)) {
                continue;
            }
            if let Some(entry) = next.get(&path) {
                index
                    .add(entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                adds.push(entry);
            } else if staged.is_some() {
                let path = std::str::from_utf8(&path).map_err(|error| {
                    index_input_error(&format!("merge index path is not UTF-8: {error}"))
                })?;
                index
                    .remove_path(Path::new(path))
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }
        let advanced = index
            .iter()
            .map(|entry| (entry.path, (entry.id, entry.mode)))
            .collect::<BTreeMap<_, _>>();
        if protected
            .iter()
            .any(|(path, entry)| advanced.get(path).copied() != *entry)
        {
            return Err(index_input_error(
                "automatic merge paths overlap staged changes; preserve the index and resolve the overlap before retrying",
            ));
        }
        self.write_advanced_index(&mut index, adds.into_iter())
    }

    fn write_advanced_index<'a>(
        &self,
        index: &mut git2::Index,
        adds: impl Iterator<Item = &'a git2::IndexEntry>,
    ) -> Result<(), GitRepositoryError> {
        // A user can edit an automatic merge path before continuing. Only cache stat data
        // when libgit2 verifies the worktree content against the new index entry.
        let mut regular = adds
            .filter(|entry| matches!(entry.mode, 0o100644 | 0o100755))
            .peekable();
        if regular.peek().is_some() {
            let mut options = DiffOptions::new();
            options.disable_pathspec_match(true).update_index(true);
            for entry in regular {
                options.pathspec(entry.path.as_slice());
            }
            self._repository
                .diff_index_to_workdir(Some(index), Some(&mut options))
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn stage_resolved_paths(&self, paths: &[String]) -> Result<(), GitRepositoryError> {
        if paths.is_empty() {
            return Ok(());
        }
        for path in paths {
            validate_repository_relative_path(Path::new(path))?;
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut staging_pair: Option<(git2::Repository, git2::Index)> = None;
        for path_str in paths {
            let relative = Path::new(path_str);
            match self.read_worktree_bytes(relative)? {
                Some(bytes) => {
                    if index.has_conflicts()
                        && (1..=3).any(|stage| index.get_path(relative, stage).is_some())
                    {
                        return Err(index_input_error(
                            "cannot stage a path with unresolved index conflicts",
                        ));
                    }
                    if staging_pair.is_none() {
                        let staging_repository = open_native_repository(self._repository.path())
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                        let staging_index = staging_repository
                            .index()
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                        staging_pair = Some((staging_repository, staging_index));
                    }
                    let Some((_, staging_index)) = staging_pair.as_mut() else {
                        return Err(index_input_error("staging index handle was unavailable"));
                    };
                    staging_index
                        .add_path(relative)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    let mut entry = staging_index.get_path(relative, 0).ok_or_else(|| {
                        index_input_error("staging succeeded without creating an index entry")
                    })?;
                    if entry.mode & 0o170000 == 0o100000 {
                        let cleaned = self.clean_worktree_form(relative, &bytes)?;
                        entry.id = self
                            ._repository
                            .blob(&cleaned)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                None => {
                    if index.get_path(relative, 0).is_some()
                        || (1..=3).any(|stage| index.get_path(relative, stage).is_some())
                    {
                        index
                            .remove_path(relative)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                }
            }
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn reset_index_to_tree_incremental(
        &self,
        tree_id: Oid,
    ) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:write-index");
        let tree = self
            ._repository
            .find_tree(tree_id)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut changed_paths: BTreeSet<String> = BTreeSet::new();
        let mut fallback = false;
        if index.has_conflicts() {
            for entry in index.iter() {
                let stage = ((entry.flags >> 12) & 0x3) as i32;
                if (1..=3).contains(&stage) {
                    match std::str::from_utf8(&entry.path) {
                        Ok(path) => {
                            changed_paths.insert(path.to_owned());
                        }
                        Err(_) => {
                            fallback = true;
                            break;
                        }
                    }
                }
            }
        }
        if !fallback {
            let mut diff_opts = git2::DiffOptions::new();
            diff_opts
                .include_typechange(true)
                .include_typechange_trees(false)
                .ignore_filemode(false)
                .disable_pathspec_match(true);
            let diff = self
                ._repository
                .diff_tree_to_index(Some(&tree), Some(&index), Some(&mut diff_opts))
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for delta in diff.deltas() {
                let Some(path_bytes) = delta
                    .new_file()
                    .path_bytes()
                    .or_else(|| delta.old_file().path_bytes())
                else {
                    continue;
                };
                match std::str::from_utf8(path_bytes) {
                    Ok(path) => {
                        changed_paths.insert(path.to_owned());
                    }
                    Err(_) => {
                        fallback = true;
                        break;
                    }
                }
            }
        }
        if fallback || changed_paths.len() > 256 {
            index
                .read_tree(&tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            return index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)));
        }
        if changed_paths.is_empty() {
            return Ok(());
        }
        let mut adds: Vec<git2::IndexEntry> = Vec::new();
        for path in &changed_paths {
            let rel = Path::new(path);
            let _ = index.conflict_remove(rel);
            match tree.get_path(rel) {
                Ok(entry) if entry.kind() != Some(git2::ObjectType::Tree) => {
                    adds.push(git2::IndexEntry {
                        ctime: git2::IndexTime::new(0, 0),
                        mtime: git2::IndexTime::new(0, 0),
                        dev: 0,
                        ino: 0,
                        mode: entry.filemode() as u32,
                        uid: 0,
                        gid: 0,
                        file_size: 0,
                        id: entry.id(),
                        flags: 0,
                        flags_extended: 0,
                        path: path.as_bytes().to_vec(),
                    });
                }
                Ok(_) => {
                    if index.get_path(rel, 0).is_some() {
                        index
                            .remove_path(rel)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                }
                Err(error) if error.code() == ErrorCode::NotFound => {
                    if index.get_path(rel, 0).is_some() {
                        index
                            .remove_path(rel)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                }
                Err(error) => {
                    return Err(GitRepositoryError::Index(error_details(error)));
                }
            }
        }
        for entry in &adds {
            index
                .add(entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn check_ignored_checkout_collisions(
        &self,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let current = self
            ._repository
            .head()
            .and_then(|head| head.peel_to_tree())
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let root = self
            ._repository
            .workdir()
            .ok_or_else(|| index_input_error("force pull requires a working tree"))?;
        for entry in self.list_tree(target)? {
            if entry.kind == Some(git2::ObjectType::Tree) {
                continue;
            }
            let path = Path::new(&entry.path);
            let absolute = root.join(path);
            let metadata = match std::fs::symlink_metadata(&absolute) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(index_file_error(&absolute, error)),
            };
            match current.get_path(path) {
                Ok(entry) if entry.kind() != Some(git2::ObjectType::Tree) && !metadata.is_dir() => {
                    continue;
                }
                Ok(_) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
            }
            let mut candidates = vec![entry.path.clone()];
            if metadata.is_dir() {
                candidates.extend(
                    self.untracked_paths(true)?
                        .into_iter()
                        .filter(|candidate| Path::new(candidate).starts_with(path)),
                );
            }
            for candidate in candidates {
                if self
                    ._repository
                    .status_should_ignore(Path::new(&candidate))
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?
                {
                    return Err(index_input_error(&format!(
                        "ignored file blocks force pull: {candidate}"
                    )));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn save_recovery_stash(
        &self,
        message: &str,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        // Native stash can clean files before it reports a locked index.
        self.with_index_transaction(|| Ok::<_, GitRepositoryError>(()))?;
        let mut repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let signature = repository
            .signature()
            .or_else(|_| Signature::now("Soda recovery", "recovery@soda.invalid"))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        match repository.stash_save(
            &signature,
            message,
            Some(git2::StashFlags::INCLUDE_UNTRACKED),
        ) {
            Ok(stash) => Ok(Some(stash)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(GitRepositoryError::Index(error_details(error))),
        }
    }

    pub(crate) fn find_recovery_stash(
        &self,
        message: &str,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        let mut repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut selected = None;
        repository
            .stash_foreach(|_, saved_message, oid| {
                if saved_message.ends_with(message) {
                    selected = Some(*oid);
                    false
                } else {
                    true
                }
            })
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(selected)
    }

    pub(crate) fn apply_recovery_stash(&self, stash: Oid) -> Result<(), GitRepositoryError> {
        let saved = self.commit_start(stash)?;
        if saved
            .parent_id(0)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?
            != self.head_commit()?
        {
            return Err(index_input_error(
                "recovery stash does not belong to the current HEAD",
            ));
        }
        let mut transaction = OwnedReferenceTransaction::new(self)?;
        transaction.lock_ref("refs/stash", GitRepositoryError::Reference)?;
        let _transaction = transaction;
        let mut repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut selected = None;
        repository
            .stash_foreach(|index, _, oid| {
                if *oid == stash {
                    selected = Some(index);
                    false
                } else {
                    true
                }
            })
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let selected = selected.ok_or_else(|| {
            index_input_error(&format!(
                "recovery stash {stash} is no longer listed; recover it with git stash apply --index {stash}"
            ))
        })?;
        let mut options = git2::StashApplyOptions::new();
        options.reinstantiate_index();
        repository
            .stash_apply(selected, Some(&mut options))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub fn commit_added_files(
        &self,
        files: &[(PathBuf, Vec<u8>, i32)],
        message: &str,
        author: &GitSignature,
        committer: &GitSignature,
    ) -> Result<Oid, GitRepositoryError> {
        let changes = files
            .iter()
            .map(|(path, contents, mode)| GitCommitFile::Upsert {
                path: path.clone(),
                contents: contents.clone(),
                mode: *mode,
            })
            .collect::<Vec<_>>();
        self.commit_files(&changes, message, author, committer)
    }

    pub fn commit_files(
        &self,
        files: &[GitCommitFile],
        message: &str,
        author: &GitSignature,
        committer: &GitSignature,
    ) -> Result<Oid, GitRepositoryError> {
        let mut phases = crate::perf::Steps::start("git:build-tree");
        let parent = self.optional_head_commit()?;
        let candidate = self.candidate_tree(parent, files, false)?;
        phases.next("git:write-pack");
        let tree = candidate
            .persist()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        phases.next("git:commit");
        let parent_oids = parent.into_iter().collect::<Vec<_>>();
        self.commit_object(tree, &parent_oids, message, author, committer)
    }

    pub(crate) fn candidate_tree<'a>(
        &'a self,
        parent: Option<Oid>,
        files: &'a [GitCommitFile],
        preview: bool,
    ) -> Result<CandidateTree<'a>, GitRepositoryError> {
        // Collect changed objects in one pack instead of writing each loose object.
        let scratch = if preview || !files.is_empty() {
            let scratch = open_native_repository(&self.info.git_dir)
                .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
            scratch
                .odb()
                .and_then(|odb| odb.add_new_mempack_backend(3).map(|_| ()))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            Some(scratch)
        } else {
            None
        };
        let repository = scratch.as_ref().unwrap_or(&self._repository);
        let id = self.write_candidate_tree(parent, files, repository)?;
        Ok(CandidateTree {
            id,
            scratch,
            destination: &self._repository,
            files,
        })
    }

    fn write_candidate_tree(
        &self,
        parent: Option<Oid>,
        files: &[GitCommitFile],
        repository: &Repository,
    ) -> Result<Oid, GitRepositoryError> {
        let parent_tree = if let Some(parent) = parent {
            Some(
                repository
                    .find_commit(parent)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                    .tree()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?,
            )
        } else {
            None
        };
        if let (
            Some(tree),
            [GitCommitFile::Upsert {
                path,
                contents,
                mode,
            }],
        ) = (parent_tree.as_ref(), files)
        {
            if matches!(*mode, 0o100644 | 0o100755 | 0o120000) {
                validate_repository_relative_path(path)?;
                let path_text = path.to_str().ok_or(GitRepositoryError::NonUtf8Path)?;
                let entry = match tree.get_path(path) {
                    Ok(entry) => Some(entry),
                    Err(error) if error.code() == ErrorCode::NotFound => None,
                    Err(error) => {
                        return Err(GitRepositoryError::Reference(error_details(error)));
                    }
                };
                if entry.is_some_and(|entry| entry.kind() == Some(git2::ObjectType::Blob)) {
                    // An existing single file only needs its ancestor trees, not the full index.
                    let oid = repository
                        .blob(contents)
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    return patch_tree_with_entries(
                        repository,
                        Some(tree),
                        &[(path_text, Some((oid, *mode as u32)))],
                    );
                }
            }
        }
        let mut index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if let Some(parent_tree) = parent_tree {
            index
                .read_tree(&parent_tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }

        for file in files {
            match file {
                GitCommitFile::Upsert {
                    path,
                    contents,
                    mode,
                } => {
                    validate_repository_relative_path(path)?;
                    let path_text = path.to_str().ok_or(GitRepositoryError::NonUtf8Path)?;
                    let oid = repository
                        .blob(contents)
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    let prior_entry = index.get_path(path, 0);
                    let mut entry = prior_entry.unwrap_or(git2::IndexEntry {
                        ctime: git2::IndexTime::new(0, 0),
                        mtime: git2::IndexTime::new(0, 0),
                        dev: 0,
                        ino: 0,
                        mode: 0,
                        uid: 0,
                        gid: 0,
                        file_size: contents.len() as u32,
                        id: oid,
                        flags: 0,
                        flags_extended: 0,
                        path: path_text.as_bytes().to_vec(),
                    });
                    entry.id = oid;
                    entry.mode = *mode as u32;
                    entry.file_size = contents.len() as u32;
                    entry.flags &= !0x3000;
                    entry.path = path_text.as_bytes().to_vec();
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                GitCommitFile::Delete { path } => {
                    validate_repository_relative_path(path)?;
                    index
                        .remove_path(path)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
        }

        index
            .write_tree_to(repository)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn fetch_branch_tracking(
        &self,
        remote: &str,
        branch: &str,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        crate::progress::phase("Fetching remote changes");
        let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        match self.fetch_remote(remote, &[refspec.as_str()]) {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(None),
            Err(error) if error.is_missing_remote_branch() => return Ok(None),
            Err(error) => return Err(error),
        }
        let tracking_ref = format!("refs/remotes/{remote}/{branch}");
        match self.resolve_reference(&tracking_ref) {
            Ok(reference) => Ok(reference.target),
            Err(error) if error.is_missing_reference() => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn require_commit_allowed(&self) -> Result<(), GitRepositoryError> {
        crate::config::require_commit_allowed(&self.info().common_git_dir).map_err(|error| {
            GitRepositoryError::Config(GitErrorDetails {
                code: "CommitPolicy".to_owned(),
                message: error.to_string(),
            })
        })
    }

    pub fn commit_object(
        &self,
        tree: Oid,
        parent_oids: &[Oid],
        message: &str,
        author: &GitSignature,
        committer: &GitSignature,
    ) -> Result<Oid, GitRepositoryError> {
        let tree_object = self
            ._repository
            .find_object(tree, None)
            .map_err(|error| commit_object_lookup_error("tree", tree, error))?;
        if tree_object.kind() != Some(git2::ObjectType::Tree) {
            return Err(invalid_commit_object_error("tree", tree));
        }
        let tree = self
            ._repository
            .find_tree(tree)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let parents = parent_oids
            .iter()
            .map(|parent_oid| {
                let parent_object = self
                    ._repository
                    .find_object(*parent_oid, None)
                    .map_err(|error| commit_object_lookup_error("parent", *parent_oid, error))?;
                if parent_object.kind() != Some(git2::ObjectType::Commit) {
                    return Err(invalid_commit_object_error("parent", *parent_oid));
                }
                self._repository
                    .find_commit(*parent_oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        let parent_refs = parents.iter().collect::<Vec<_>>();
        if author.email.is_empty() || committer.email.is_empty() {
            let author_header = commit_signature_header(author)?;
            let committer_header = commit_signature_header(committer)?;
            if message.contains('\0') {
                return Err(GitRepositoryError::Reference(error_details(
                    git2::Error::from_str("commit message contains a NUL byte"),
                )));
            }
            let mut contents = format!("tree {}\n", tree.id());
            for parent in parent_oids {
                contents.push_str(&format!("parent {parent}\n"));
            }
            contents.push_str(&format!(
                "author {author_header}committer {committer_header}\n"
            ));
            contents.push_str(message);
            self.require_commit_allowed()?;
            return self
                ._repository
                .odb()
                .and_then(|odb| odb.write(git2::ObjectType::Commit, contents.as_bytes()))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)));
        }
        let author = commit_signature(author)?;
        let committer = commit_signature(committer)?;

        self.require_commit_allowed()?;
        self._repository
            .commit(None, &author, &committer, message, &tree, &parent_refs)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn add_cacheinfo<P: AsRef<Path>>(
        &self,
        mode: i32,
        oid: Oid,
        path: P,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        if mode <= 0 {
            return Err(GitRepositoryError::Index(GitErrorDetails {
                code: "InvalidMode".to_owned(),
                message: "index mode must be positive".to_owned(),
            }));
        }
        let path = path.to_str().ok_or(GitRepositoryError::NonUtf8Path)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let prior_entry = index.get_path(Path::new(path), 0);
        let has_entry = (0..=3).any(|stage| index.get_path(Path::new(path), stage).is_some());
        if has_entry {
            index
                .remove_path(Path::new(path))
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        let mut entry = prior_entry.unwrap_or(git2::IndexEntry {
            ctime: git2::IndexTime::new(0, 0),
            mtime: git2::IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0,
            uid: 0,
            gid: 0,
            file_size: 0,
            id: oid,
            flags: 0,
            flags_extended: 0,
            path: path.as_bytes().to_vec(),
        });
        if entry.id != oid {
            // A different blob invalidates the cached worktree size and times.
            entry.ctime = git2::IndexTime::new(0, 0);
            entry.mtime = git2::IndexTime::new(0, 0);
            entry.file_size = 0;
        }
        entry.id = oid;
        entry.mode = mode as u32;
        entry.flags &= !0x3000;
        entry.path = path.as_bytes().to_vec();
        index
            .add(&entry)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn synchronize_cacheinfo(
        &self,
        updates: &[(PathBuf, Option<(i32, Oid)>)],
    ) -> Result<(), GitRepositoryError> {
        self.synchronize_cacheinfo_with_stats(updates, None)
    }

    pub(crate) fn synchronize_committed_index_paths(
        &self,
        commit: Oid,
        paths: &[String],
        worktree_stats: &std::collections::HashMap<PathBuf, std::fs::Metadata>,
    ) -> Result<(), GitRepositoryError> {
        let tree = self
            ._repository
            .find_commit(commit)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut updates = Vec::with_capacity(paths.len());
        for path in paths {
            let path = Path::new(path);
            let entry = match tree.get_path(path) {
                Ok(entry) => entry,
                Err(error) if error.code() == ErrorCode::NotFound => {
                    updates.push((path.to_path_buf(), None));
                    continue;
                }
                Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
            };
            let index_mode = match entry.filemode() {
                0o100644 => 0o100644,
                0o100755 => 0o100755,
                mode => {
                    return Err(GitRepositoryError::Index(GitErrorDetails {
                        code: "UnsupportedFileMode".to_owned(),
                        message: format!(
                            "unsupported committed file mode for {}: {mode:o}",
                            path.display()
                        ),
                    }));
                }
            };
            if entry.kind() != Some(git2::ObjectType::Blob) {
                return Err(GitRepositoryError::Index(GitErrorDetails {
                    code: "MissingBlob".to_owned(),
                    message: format!("committed path {} has no blob", path.display()),
                }));
            }
            updates.push((path.to_path_buf(), Some((index_mode, entry.id()))));
        }
        self.synchronize_cacheinfo_with_stats(&updates, Some(worktree_stats))
    }

    fn synchronize_cacheinfo_with_stats(
        &self,
        updates: &[(PathBuf, Option<(i32, Oid)>)],
        worktree_stats: Option<&std::collections::HashMap<PathBuf, std::fs::Metadata>>,
    ) -> Result<(), GitRepositoryError> {
        for (path, update) in updates {
            validate_repository_relative_path(path)?;
            if update.is_some_and(|(mode, _)| mode <= 0) {
                return Err(GitRepositoryError::Index(GitErrorDetails {
                    code: "InvalidMode".to_owned(),
                    message: "index mode must be positive".to_owned(),
                }));
            }
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        // Apply removals before upserts so case-only renames on case-insensitive indices never
        // delete the newly added casing.
        for (path, update) in updates {
            if update.is_some() {
                continue;
            }
            let Some(path) = path.to_str() else {
                return Err(GitRepositoryError::NonUtf8Path);
            };
            let path_ref = Path::new(path);
            let has_entry = (0..=3).any(|stage| index.get_path(path_ref, stage).is_some());
            if has_entry {
                index
                    .remove_path(path_ref)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }
        for (path, update) in updates {
            let Some((mode, oid)) = update else {
                continue;
            };
            let Some(path_str) = path.to_str() else {
                return Err(GitRepositoryError::NonUtf8Path);
            };
            let path_ref = Path::new(path_str);
            let prior_entry = index.get_path(path_ref, 0);
            let has_entry = (0..=3).any(|stage| index.get_path(path_ref, stage).is_some());
            if has_entry {
                index
                    .remove_path(path_ref)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            let mut entry = prior_entry.unwrap_or(git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: *oid,
                flags: 0,
                flags_extended: 0,
                path: path_str.as_bytes().to_vec(),
            });
            if let Some(meta) = worktree_stats.and_then(|stats| stats.get(path)) {
                // WHY: Populate live worktree stat metadata for full-file submits so subsequent
                // status/submit commands do not re-hash just-submitted files from a zeroed stat cache.
                populate_index_entry_stat(&mut entry, meta);
            } else if entry.id != *oid {
                entry.ctime = git2::IndexTime::new(0, 0);
                entry.mtime = git2::IndexTime::new(0, 0);
                entry.file_size = 0;
            }
            entry.id = *oid;
            entry.mode = *mode as u32;
            entry.flags &= !0x3000;
            entry.path = path_str.as_bytes().to_vec();
            index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn add_worktree_path<P: AsRef<Path>>(
        &self,
        path: P,
        mode: i32,
    ) -> Result<Oid, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let bytes = self.read_worktree_bytes(path)?.ok_or_else(|| {
            GitRepositoryError::Index(GitErrorDetails {
                code: "MissingWorktreeFile".to_owned(),
                message: format!("worktree file is missing: {}", path.display()),
            })
        })?;
        let oid = self
            ._repository
            .blob(&bytes)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        self.add_cacheinfo(mode, oid, path)?;
        Ok(oid)
    }

    pub fn remove_path<P: AsRef<Path>>(&self, path: P) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let has_entry = (0..=3).any(|stage| index.get_path(path, stage).is_some());
        if !has_entry {
            return Ok(());
        }
        index
            .remove_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn stage_path<P: AsRef<Path>>(&self, path: P) -> Result<IndexRollback, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if (1..=3).any(|stage| index.get_path(path, stage).is_some()) {
            return Err(index_input_error(
                "cannot stage a path with unresolved index conflicts",
            ));
        }
        let prior_entry = index.get_path(path, 0);
        // Prepare native metadata before a cleaner can change the worktree.
        // A separate handle keeps failed conversion out of this repository's cached index.
        let staging_repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut staging_index = staging_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        staging_index
            .add_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut entry = staging_index.get_path(path, 0).ok_or_else(|| {
            index_input_error("staging succeeded without creating an index entry")
        })?;
        if entry.mode & 0o170000 == 0o100000 {
            let bytes = self
                .read_worktree_bytes(path)?
                .ok_or_else(|| index_input_error("worktree file disappeared while staging"))?;
            let bytes = self.clean_worktree_form(path, &bytes)?;
            entry.id = self
                ._repository
                .blob(&bytes)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .add(&entry)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let expected_entry = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?
            .get_path(path, 0)
            .ok_or_else(|| {
                index_input_error("staging succeeded without creating an index entry")
            })?;
        Ok(IndexRollback {
            path: path.to_path_buf(),
            prior_entry,
            repository_git_dir: self._repository.path().to_path_buf(),
            expected_entry,
        })
    }

    pub fn rollback_stage(&self, rollback: IndexRollback) -> Result<(), GitRepositoryError> {
        if rollback.repository_git_dir != self._repository.path() {
            return Err(rollback_conflict_error(
                "rollback token belongs to a different repository",
            ));
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        let current_entry = index.get_path(&rollback.path, 0);
        if current_entry
            .as_ref()
            .is_none_or(|entry| !same_index_entry(entry, &rollback.expected_entry))
        {
            return Err(rollback_conflict_error(
                "repository index entry changed since staging",
            ));
        }
        index
            .remove_path(&rollback.path)
            .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        if let Some(entry) = rollback.prior_entry {
            index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        Ok(())
    }

    pub(super) fn validate_object_format(
        object_format: ObjectFormat,
    ) -> Result<ObjectFormat, GitRepositoryError> {
        match object_format {
            ObjectFormat::Sha1 => Ok(ObjectFormat::Sha1),
            ObjectFormat::Sha256 => Err(GitRepositoryError::UnsupportedObjectFormat {
                format: ObjectFormat::Sha256,
            }),
        }
    }

    pub(super) fn commit_start(&self, start: Oid) -> Result<git2::Commit<'_>, GitRepositoryError> {
        let object = self._repository.find_object(start, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_commit_start_error(start)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(start));
        }
        self._repository
            .find_commit(start)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub(super) fn collect_tree_objects(
        &self,
        tree: &git2::Tree<'_>,
        excluded: &BTreeSet<Oid>,
        objects: &mut BTreeMap<Oid, Option<String>>,
    ) -> Result<(), GitRepositoryError> {
        if !excluded.contains(&tree.id()) {
            objects.entry(tree.id()).or_insert(None);
        }

        let mut path_error = None;
        let walk_result = tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
            let name = match entry.name() {
                Ok(name) => name,
                Err(_) => {
                    path_error = Some(GitRepositoryError::NonUtf8Path);
                    return git2::TreeWalkResult::Abort;
                }
            };
            if excluded.contains(&entry.id()) {
                return git2::TreeWalkResult::Ok;
            }

            match entry.kind() {
                Some(git2::ObjectType::Blob) => {
                    let path = format!("{root}{name}");
                    if let Some(existing) = objects.get_mut(&entry.id()) {
                        if existing
                            .as_deref()
                            .is_none_or(|current| path.as_str() < current)
                        {
                            *existing = Some(path);
                        }
                    } else {
                        objects.insert(entry.id(), Some(path));
                    }
                }
                _ => {
                    objects.entry(entry.id()).or_insert(None);
                }
            }
            git2::TreeWalkResult::Ok
        });
        if let Some(error) = path_error {
            return Err(error);
        }
        walk_result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(())
    }
}

type TreePatchEntry<'a> = (&'a str, Option<(Oid, u32)>);

fn patch_tree_with_entries(
    repository: &git2::Repository,
    base_tree: Option<&git2::Tree<'_>>,
    entries: &[TreePatchEntry<'_>],
) -> Result<Oid, GitRepositoryError> {
    let mut builder = repository
        .treebuilder(base_tree)
        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
    let mut nested: BTreeMap<&str, Vec<TreePatchEntry<'_>>> = BTreeMap::new();
    for &(path, value) in entries {
        if let Some((head, tail)) = path.split_once('/') {
            nested.entry(head).or_default().push((tail, value));
        } else {
            match value {
                Some((oid, mode)) => {
                    builder
                        .insert(path, oid, mode as i32)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                None => {
                    if builder
                        .get(path)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?
                        .is_some()
                    {
                        builder
                            .remove(path)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                }
            }
        }
    }
    for (dir, child_entries) in nested {
        let existing_child = match base_tree.and_then(|tree| tree.get_name(dir)) {
            Some(entry) if entry.kind() == Some(git2::ObjectType::Tree) => Some(
                repository
                    .find_tree(entry.id())
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?,
            ),
            _ => None,
        };
        let child_oid =
            patch_tree_with_entries(repository, existing_child.as_ref(), &child_entries)?;
        let child_tree = repository
            .find_tree(child_oid)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if child_tree.is_empty() {
            if builder
                .get(dir)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?
                .is_some()
            {
                builder
                    .remove(dir)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        } else {
            builder
                .insert(dir, child_oid, 0o040000)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
    }
    builder
        .write()
        .map_err(|error| GitRepositoryError::Index(error_details(error)))
}

pub(super) fn populate_index_entry_stat(entry: &mut git2::IndexEntry, meta: &std::fs::Metadata) {
    let Ok(file_size) = u32::try_from(meta.len()) else {
        entry.ctime = git2::IndexTime::new(0, 0);
        entry.mtime = git2::IndexTime::new(0, 0);
        entry.file_size = 0;
        return;
    };
    let Some(mtime) = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
    else {
        entry.ctime = git2::IndexTime::new(0, 0);
        entry.mtime = git2::IndexTime::new(0, 0);
        entry.file_size = 0;
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        entry.ctime = git2::IndexTime::new(meta.ctime() as i32, meta.ctime_nsec() as u32);
        entry.mtime = git2::IndexTime::new(mtime.as_secs() as i32, mtime.subsec_nanos());
        entry.dev = meta.dev() as u32;
        entry.ino = meta.ino() as u32;
        entry.uid = meta.uid();
        entry.gid = meta.gid();
        entry.file_size = file_size;
    }
    #[cfg(not(unix))]
    {
        let Some(ctime) = meta
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        else {
            entry.ctime = git2::IndexTime::new(0, 0);
            entry.mtime = git2::IndexTime::new(0, 0);
            entry.file_size = 0;
            return;
        };
        entry.ctime = git2::IndexTime::new(ctime.as_secs() as i32, ctime.subsec_nanos());
        entry.mtime = git2::IndexTime::new(mtime.as_secs() as i32, mtime.subsec_nanos());
        entry.dev = 0;
        entry.ino = 0;
        entry.uid = 0;
        entry.gid = 0;
        entry.file_size = file_size;
    }
}

/// Wraps a libgit2 reference transaction so every locked reference records a
/// `.soda-owner` sidecar while held and releases its sidecar only after the
/// underlying libgit2 transaction commits or drops.
pub(super) struct OwnedReferenceTransaction<'repo> {
    git_dir: PathBuf,
    common_git_dir: PathBuf,
    transaction: Option<git2::Transaction<'repo>>,
    owners: Vec<(PathBuf, PathBuf, String)>,
}

impl<'repo> OwnedReferenceTransaction<'repo> {
    pub(super) fn new(repo: &'repo GitRepository) -> Result<Self, GitRepositoryError> {
        let transaction = repo
            ._repository
            .transaction()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let info = repo.info();
        Ok(Self {
            git_dir: info.git_dir.clone(),
            common_git_dir: info.common_git_dir.clone(),
            transaction: Some(transaction),
            owners: Vec::new(),
        })
    }

    pub(super) fn lock_ref<F>(
        &mut self,
        reference_name: &str,
        map_err: F,
    ) -> Result<(), GitRepositoryError>
    where
        F: Fn(GitErrorDetails) -> GitRepositoryError,
    {
        let Some(transaction) = self.transaction.as_mut() else {
            return Err(map_err(GitErrorDetails {
                code: "TransactionClosed".to_owned(),
                message: format!(
                    "reference transaction already closed before locking {reference_name}"
                ),
            }));
        };
        transaction
            .lock_ref(reference_name)
            .map_err(|error| map_err(error_details(error)))?;
        let (anchor_dir, lock_path) =
            reference_lock_location(&self.git_dir, &self.common_git_dir, reference_name);
        let owner = crate::git::reference_locks::write_git_reference_lock_owner(
            &anchor_dir,
            &lock_path,
            reference_name,
        )
        .map_err(|error| {
            map_err(GitErrorDetails {
                code: format!("Io({:?})", error.kind()),
                message: format!(
                    "could not record reference lock owner {}: {error}",
                    lock_path.display()
                ),
            })
        })?;
        self.owners.push((anchor_dir, lock_path, owner.token));
        Ok(())
    }

    pub(super) fn set_target<F>(
        &mut self,
        reference_name: &str,
        target: Oid,
        sig: Option<&Signature<'_>>,
        msg: &str,
        map_err: F,
    ) -> Result<(), GitRepositoryError>
    where
        F: Fn(GitErrorDetails) -> GitRepositoryError,
    {
        let Some(transaction) = self.transaction.as_mut() else {
            return Err(map_err(GitErrorDetails {
                code: "TransactionClosed".to_owned(),
                message: format!(
                    "reference transaction already closed before updating {reference_name}"
                ),
            }));
        };
        transaction
            .set_target(reference_name, target, sig, msg)
            .map_err(|error| map_err(error_details(error)))
    }

    pub(super) fn set_symbolic_target<F>(
        &mut self,
        reference_name: &str,
        target: &str,
        sig: Option<&Signature<'_>>,
        msg: &str,
        map_err: F,
    ) -> Result<(), GitRepositoryError>
    where
        F: Fn(GitErrorDetails) -> GitRepositoryError,
    {
        let Some(transaction) = self.transaction.as_mut() else {
            return Err(map_err(GitErrorDetails {
                code: "TransactionClosed".to_owned(),
                message: format!(
                    "reference transaction already closed before updating {reference_name}"
                ),
            }));
        };
        transaction
            .set_symbolic_target(reference_name, target, sig, msg)
            .map_err(|error| map_err(error_details(error)))
    }

    pub(super) fn commit<F>(mut self, map_err: F) -> Result<(), GitRepositoryError>
    where
        F: Fn(GitErrorDetails) -> GitRepositoryError,
    {
        let Some(transaction) = self.transaction.take() else {
            return Err(map_err(GitErrorDetails {
                code: "TransactionClosed".to_owned(),
                message: "reference transaction already closed before commit".to_owned(),
            }));
        };
        let result = transaction
            .commit()
            .map_err(|error| map_err(error_details(error)));
        self.release_owners();
        result
    }

    fn release_owners(&mut self) {
        for (anchor_dir, lock_path, token) in self.owners.drain(..).rev() {
            crate::git::reference_locks::release_git_reference_lock_owner(
                &anchor_dir,
                &lock_path,
                &token,
            );
        }
    }
}

impl Drop for OwnedReferenceTransaction<'_> {
    fn drop(&mut self) {
        // INVARIANT: Drop the libgit2 transaction first so `.lock` files are
        // removed before releasing their `.soda-owner` sidecars.
        self.transaction.take();
        self.release_owners();
    }
}

fn reference_lock_location(
    git_dir: &Path,
    common_git_dir: &Path,
    reference_name: &str,
) -> (PathBuf, PathBuf) {
    let (anchor_dir, relative_lock) =
        crate::git::reference_locks::reference_lock_anchor(git_dir, common_git_dir, reference_name);
    (anchor_dir.to_path_buf(), anchor_dir.join(relative_lock))
}
