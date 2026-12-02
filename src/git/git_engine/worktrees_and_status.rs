use super::*;

pub(crate) struct WorktreeStatusNormalizer<'a> {
    repo: &'a GitRepository,
    index: Option<git2::Index>,
    filemode_enabled: Option<bool>,
    clean: trees_and_blobs::WorktreeCleanSession<'a>,
}

impl<'a> WorktreeStatusNormalizer<'a> {
    pub(crate) fn new(repo: &'a GitRepository) -> Self {
        Self {
            repo,
            index: None,
            filemode_enabled: None,
            clean: trees_and_blobs::WorktreeCleanSession::new_read_only(repo),
        }
    }

    fn index(&mut self) -> Result<&git2::Index, GitRepositoryError> {
        if self.index.is_none() {
            let loaded = self
                .repo
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            self.index = Some(loaded);
        }
        Ok(self.index.as_ref().expect("index initialized"))
    }

    fn filemode_enabled(&mut self) -> Result<bool, GitRepositoryError> {
        if let Some(enabled) = self.filemode_enabled {
            return Ok(enabled);
        }
        let enabled = match self.repo.local_config_value("core.filemode")? {
            None => !cfg!(windows),
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "" | "true" | "yes" | "on" | "1" => true,
                "false" | "no" | "off" | "0" => false,
                _ => return Err(malformed_checkout_config("core.filemode", &value)),
            },
        };
        self.filemode_enabled = Some(enabled);
        Ok(enabled)
    }

    pub(crate) fn normalize(
        &mut self,
        path: &Path,
        mut status: LibgitStatus,
    ) -> Result<LibgitStatus, GitRepositoryError> {
        if status.contains(LibgitStatus::WT_DELETED) && !status.contains(LibgitStatus::CONFLICTED) {
            let index = self.index()?;
            if index.get_path(path, 0).is_some_and(|entry| {
                entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
            }) {
                // libgit2 reports sparse omissions as deletes. Keep staged changes intact.
                status.remove(LibgitStatus::WT_DELETED);
            }
        }
        if !status.contains(LibgitStatus::WT_MODIFIED)
            || status.intersects(
                LibgitStatus::CONFLICTED
                    | LibgitStatus::WT_NEW
                    | LibgitStatus::WT_DELETED
                    | LibgitStatus::WT_RENAMED
                    | LibgitStatus::WT_TYPECHANGE,
            )
        {
            return Ok(status);
        }

        if !self.repo.needs_checkout_form_normalization(path)? {
            return Ok(status);
        }

        let Some(entry) = self.index()?.get_path(path, 0) else {
            return Ok(status);
        };
        let index_executable = match entry.mode {
            0o100644 => false,
            0o100755 => true,
            _ => return Ok(status),
        };

        let worktree = self.repo.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let worktree_path = worktree.join(path);
        let metadata = match std::fs::symlink_metadata(&worktree_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(status),
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        if !metadata.file_type().is_file() {
            return Ok(status);
        }

        if self.filemode_enabled()? {
            #[cfg(unix)]
            let worktree_executable = {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let worktree_executable = false;
            if worktree_executable != index_executable {
                return Ok(status);
            }
        }

        let bytes = match std::fs::read(&worktree_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(status),
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        let clean = self.clean.clean_worktree_form(path, &bytes)?;
        let blob = self
            .repo
            ._repository
            .find_blob(entry.id)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if clean == blob.content() {
            Ok(status & !LibgitStatus::WT_MODIFIED)
        } else {
            Ok(status)
        }
    }

    pub(crate) fn finish(self) -> Result<(), GitRepositoryError> {
        self.clean.finish()
    }
}

impl GitRepository {
    pub fn worktree_status(&self) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        self.worktree_status_with_normalization(true)
    }

    pub(crate) fn raw_worktree_status(&self) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        self.worktree_status_with_normalization(false)
    }

    pub(crate) fn missing_index_stat_paths(&self) -> Result<Vec<String>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .iter()
            .filter(|entry| {
                matches!(entry.mode, 0o100644 | 0o100755)
                    && entry.flags & 0x3000 == 0
                    && entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()
                        == 0
                    && entry.ctime == git2::IndexTime::new(0, 0)
                    && entry.mtime == git2::IndexTime::new(0, 0)
                    && entry.file_size == 0
            })
            .map(|entry| String::from_utf8(entry.path).map_err(|_| GitRepositoryError::NonUtf8Path))
            .collect()
    }

    pub(crate) fn refresh_index_stat_cache(&self) -> Result<(usize, usize), GitRepositoryError> {
        self.refresh_index_stat_cache_inner(false)
    }

    pub(super) fn refresh_index_stat_cache_inner(
        &self,
        preserve_staged: bool,
    ) -> Result<(usize, usize), GitRepositoryError> {
        if self.missing_index_stat_paths()?.is_empty() {
            return Ok((0, 0));
        }
        self.with_index_transaction(|| {
            if !preserve_staged && !self.staged_index_paths()?.is_empty() {
                return Err(index_input_error(
                    "inspect staged content before refreshing index stat data",
                ));
            }
            let paths = self.missing_index_stat_paths()?;
            if paths.is_empty() {
                return Ok((0, 0));
            }
            let before = self.list_index_entries()?;
            let mut options = StatusOptions::new();
            options
                .show(git2::StatusShow::Workdir)
                .include_untracked(false)
                .update_index(true);
            let statuses = self
                ._repository
                .statuses(Some(&mut options))
                .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
            let dirty = statuses
                .iter()
                .map(|entry| {
                    std::str::from_utf8(entry.path_bytes())
                        .map(str::to_owned)
                        .map_err(|_| GitRepositoryError::NonUtf8Path)
                })
                .collect::<Result<BTreeSet<_>, _>>()?;
            if self.list_index_entries()? != before {
                return Err(index_input_error(
                    "index content changed during stat refresh",
                ));
            }
            let remaining = self.missing_index_stat_paths()?;
            if remaining.iter().any(|path| !dirty.contains(path)) {
                return Err(index_input_error(
                    "clean index stat data could not be refreshed",
                ));
            }
            Ok((paths.len() - remaining.len(), remaining.len()))
        })
    }

    pub(super) fn worktree_status_with_normalization(
        &self,
        normalize: bool,
    ) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .include_ignored(true)
            .recurse_untracked_dirs(true);
        let statuses = self
            ._repository
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut entries = Vec::new();
        let mut normalizer = self.worktree_status_normalizer();

        for status_entry in statuses.iter() {
            let raw_status = status_entry.status();
            let path = std::str::from_utf8(status_entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?
                .to_owned();
            let status = if normalize {
                normalizer.normalize(Path::new(&path), raw_status)?
            } else {
                raw_status
            };
            let staged = map_change_kinds(
                status,
                LibgitStatus::INDEX_NEW,
                LibgitStatus::INDEX_MODIFIED,
                LibgitStatus::INDEX_DELETED,
                LibgitStatus::INDEX_RENAMED,
                LibgitStatus::INDEX_TYPECHANGE,
            );
            let worktree = map_change_kinds(
                status,
                LibgitStatus::WT_NEW,
                LibgitStatus::WT_MODIFIED,
                LibgitStatus::WT_DELETED,
                LibgitStatus::WT_RENAMED,
                LibgitStatus::WT_TYPECHANGE,
            );
            let conflicted = status.contains(LibgitStatus::CONFLICTED);
            let ignored = status.contains(LibgitStatus::IGNORED);

            if staged.is_empty() && worktree.is_empty() && !conflicted {
                continue;
            }
            if ignored && staged.is_empty() && worktree.is_empty() && !conflicted {
                continue;
            }
            entries.push(WorktreeEntry {
                path,
                staged,
                worktree,
                conflicted,
                ignored,
            });
        }
        normalizer.finish()?;

        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub(crate) fn worktree_status_normalizer(&self) -> WorktreeStatusNormalizer<'_> {
        WorktreeStatusNormalizer::new(self)
    }

    pub(super) fn needs_checkout_form_normalization(
        &self,
        path: &Path,
    ) -> Result<bool, GitRepositoryError> {
        let encoding = self.checkout_encoding_with_flags(path, AttrCheckFlags::default())?;
        if encoding.is_some() {
            return Ok(true);
        }
        let filter =
            checkout_form_attribute(&self._repository, path, "filter", AttrCheckFlags::default())?;
        if matches!(filter, AttrValue::String(_) | AttrValue::Bytes(_)) {
            return Ok(true);
        }
        let text =
            checkout_form_attribute(&self._repository, path, "text", AttrCheckFlags::default())?;
        if !matches!(text, AttrValue::Unspecified | AttrValue::False) {
            return Ok(true);
        }
        let eol =
            checkout_form_attribute(&self._repository, path, "eol", AttrCheckFlags::default())?;
        Ok(!matches!(eol, AttrValue::Unspecified | AttrValue::False))
    }

    pub(crate) fn staged_index_paths(&self) -> Result<Vec<String>, GitRepositoryError> {
        let mut options = StatusOptions::new();
        options
            .show(git2::StatusShow::Index)
            .include_untracked(false)
            .update_index(false);
        let statuses = self
            ._repository
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        statuses
            .iter()
            .map(|entry| {
                std::str::from_utf8(entry.path_bytes())
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)
            })
            .collect()
    }

    pub(crate) fn worktree_diff_paths_scoped(
        &self,
        commit: Oid,
        paths: &[&str],
    ) -> Result<BTreeSet<String>, GitRepositoryError> {
        if self.info.worktree.is_none() {
            return Err(GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            }));
        }
        if paths.is_empty() {
            return Ok(BTreeSet::new());
        }
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = git2::DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .disable_pathspec_match(true);
        for path in paths {
            options.pathspec(path);
        }
        let diff = self
            ._repository
            .diff_tree_to_workdir(Some(&tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        diff.deltas()
            .map(|delta| {
                delta
                    .new_file()
                    .path()
                    .or_else(|| delta.old_file().path())
                    .ok_or(GitRepositoryError::NonUtf8Path)
                    .and_then(|path| {
                        path.to_str()
                            .map(str::to_owned)
                            .ok_or(GitRepositoryError::NonUtf8Path)
                    })
            })
            .collect()
    }

    pub(crate) fn staged_index_issues(
        &self,
    ) -> Result<Vec<(String, &'static str)>, GitRepositoryError> {
        let statuses = self
            ._repository
            .statuses(None)
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut issues = Vec::new();
        for entry in statuses.iter() {
            if let Some(issue) = staged_index_issue(entry.status()) {
                let path = std::str::from_utf8(entry.path_bytes())
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                issues.push((path.to_owned(), issue));
            }
        }
        issues.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(issues)
    }

    pub fn read_worktree_bytes<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let worktree_path = worktree.join(path);

        match std::fs::read(&worktree_path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(worktree_file_error(&worktree_path, error)),
        }
    }

    pub fn read_worktree_file_mode<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<GitFileMode, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let worktree_path = worktree.join(path);
        let metadata = match std::fs::symlink_metadata(&worktree_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(GitFileMode::Missing);
            }
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Ok(GitFileMode::Symlink);
        }
        if file_type.is_dir() {
            return Ok(GitFileMode::Directory);
        }
        if !file_type.is_file() {
            return Err(unsupported_worktree_file_type_error(&worktree_path));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if metadata.permissions().mode() & 0o111 != 0 {
                return Ok(GitFileMode::Executable);
            }
        }
        Ok(GitFileMode::Regular)
    }

    pub(crate) fn existing_worktree_names(&self) -> Result<BTreeSet<String>, GitRepositoryError> {
        let registrations = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut names = BTreeSet::new();
        for name in &registrations {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            // Missing checkouts must not stop orphan-ledger inspection.
            match std::fs::metadata(worktree.path()) {
                Ok(metadata) if metadata.is_dir() => {
                    names.insert(name.to_owned());
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(worktree_path_io_error(worktree.path(), error)),
            }
        }
        Ok(names)
    }

    pub(crate) fn registered_worktree_path(
        &self,
        name: &str,
    ) -> Result<Option<PathBuf>, GitRepositoryError> {
        let registrations = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for registered in &registrations {
            let registered = registered
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            if registered == name {
                let worktree = self
                    ._repository
                    .find_worktree(name)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                return Ok(Some(worktree.path().to_path_buf()));
            }
        }
        Ok(None)
    }

    pub fn list_worktrees(&self) -> Result<Vec<GitWorktreeInfo>, GitRepositoryError> {
        let common_git_dir = self._repository.commondir();
        let main_path = common_git_dir.parent().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "InvalidWorktreePath".to_owned(),
                message: "repository common git directory has no worktree parent".to_owned(),
            })
        })?;
        let main_path = main_path.to_path_buf();
        let main_repository = open_native_repository(&main_path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = vec![read_worktree_info(&main_repository, main_path)?];

        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = match self._repository.find_worktree(name) {
                Ok(worktree) => worktree,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            let path = worktree.path().to_path_buf();
            let repository = match open_native_repository(&path) {
                Ok(repository) => repository,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            entries.push(read_worktree_info(&repository, path)?);
        }

        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub fn worktree_add_detached<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        let name = validate_worktree_path(path)?;
        self.commit_start(target)?;

        match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(existing_worktree_path_error(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(worktree_path_io_error(path, error));
            }
        }

        let mut options = git2::WorktreeAddOptions::new();
        // Skip libgit2's internal HEAD checkout because it opens a fresh handle without our
        // in-memory Windows long-path fallback; target checkout runs on linked_repository below.
        options.no_checkout();
        let worktree = self
            ._repository
            .worktree(name, path, Some(&options))
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    existing_worktree_path_error(path)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let linked_repository = open_native_repository(path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let commit = linked_repository
            .find_commit(target)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        // Populate and persist the target index before checkout so libgit2's attribute
        // session reads target `.gitattributes` entries while filtering files, and let
        // `checkout_tree` update the index stat cache for the checked-out worktree.
        let mut index = linked_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        linked_repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        linked_repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        drop(index);
        drop(tree);
        drop(commit);
        drop(linked_repository);
        drop(worktree);
        Ok(())
    }

    pub fn worktree_add_detached_cow<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
        sparse_paths: Option<&[&str]>,
    ) -> Result<crate::worktree_cow::WorktreeCowReport, GitRepositoryError> {
        self.worktree_add_detached_cow_with_repository(path, target, sparse_paths)
            .map(|(report, _)| report)
    }

    pub(crate) fn worktree_add_detached_cow_with_repository<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
        sparse_paths: Option<&[&str]>,
    ) -> Result<(crate::worktree_cow::WorktreeCowReport, Self), GitRepositoryError> {
        let path = path.as_ref();
        let name = validate_worktree_path(path)?;
        let validated_sparse = match sparse_paths {
            Some(paths) => Some(validate_sparse_checkout_paths(paths)?),
            None => None,
        };
        self.commit_start(target)?;

        match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(existing_worktree_path_error(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(worktree_path_io_error(path, error));
            }
        }

        let mut options = git2::WorktreeAddOptions::new();
        options.checkout_none(true);
        let worktree = self
            ._repository
            .worktree(name, path, Some(&options))
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    existing_worktree_path_error(path)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;

        let materialize_result =
            (|| -> Result<(crate::worktree_cow::WorktreeCowReport, Self), GitRepositoryError> {
                let mut linked_git = GitRepository::discover(path)?;
                let report = crate::worktree_cow::materialize_worktree_with_backend(
                    &self._repository,
                    linked_git.native_repository(),
                    path,
                    target,
                    validated_sparse.as_deref(),
                    |oid, rel_path| {
                        linked_git
                            .read_blob_index_worktree_form(oid, rel_path)
                            .map_err(|error| error.to_string())
                    },
                    &crate::worktree_cow::NativeCowBackend,
                )
                .map_err(|error| match error {
                    crate::worktree_cow::WorktreeCowError::Git(git_error) => {
                        GitRepositoryError::Head(error_details(git_error))
                    }
                    crate::worktree_cow::WorktreeCowError::Io(message) => {
                        GitRepositoryError::Index(GitErrorDetails {
                            code: "WorktreeCowIo".to_owned(),
                            message,
                        })
                    }
                })?;
                // Refresh cached head/detached metadata after materialization detaches HEAD.
                linked_git.refresh_head_info()?;
                Ok((report, linked_git))
            })();

        drop(worktree);
        if materialize_result.is_err() {
            let _ = self.worktree_remove_force(path);
        }
        materialize_result
    }

    pub fn worktree_add_no_checkout<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        let name = validate_worktree_path(path)?;
        self.commit_start(target)?;

        match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(existing_worktree_path_error(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(worktree_path_io_error(path, error));
            }
        }

        let mut options = git2::WorktreeAddOptions::new();
        options.no_checkout();
        let worktree = self
            ._repository
            .worktree(name, path, Some(&options))
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    existing_worktree_path_error(path)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let linked_repository = open_native_repository(path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut index = linked_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .clear()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force().remove_untracked(true).remove_ignored(true);
        linked_repository
            .checkout_index(Some(&mut index), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        linked_repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        drop(index);
        drop(linked_repository);
        drop(worktree);
        Ok(())
    }

    pub fn prunable_worktrees(&self) -> Result<Vec<PrunableGitWorktree>, GitRepositoryError> {
        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();

        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = match self._repository.find_worktree(name) {
                Ok(worktree) => worktree,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            if worktree
                .is_prunable(None)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
            {
                entries.push(PrunableGitWorktree {
                    name: name.to_owned(),
                    admin_dir: self._repository.commondir().join("worktrees").join(name),
                    worktree_path: worktree.path().to_path_buf(),
                });
            }
        }

        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    pub fn prune_worktree_by_name(&self, name: &str) -> Result<bool, GitRepositoryError> {
        let worktree = match self._repository.find_worktree(name) {
            Ok(worktree) => worktree,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if !worktree
            .is_prunable(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
        {
            return Ok(false);
        }
        worktree
            .prune(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(true)
    }

    pub fn worktree_prune(&self) -> Result<(), GitRepositoryError> {
        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if worktree
                .is_prunable(None)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
            {
                worktree
                    .prune(None)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            }
        }

        Ok(())
    }

    pub fn worktree_remove_force<P: AsRef<Path>>(&self, path: P) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        let input_canonical = match path.canonicalize() {
            Ok(path) => Some(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(GitRepositoryError::Reference(GitErrorDetails {
                    code: format!("Io({:?})", error.kind()),
                    message: format!(
                        "could not resolve worktree path {}: {error}",
                        path.display()
                    ),
                }))
            }
        };
        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if !proven_worktree_path_matches(path, worktree.path(), input_canonical.as_deref())? {
                continue;
            }

            let mut prune_options = git2::WorktreePruneOptions::new();
            prune_options.valid(true).locked(true).working_tree(true);
            worktree
                .prune(Some(&mut prune_options))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            return Ok(());
        }

        Err(missing_worktree_error(path))
    }

    pub fn sparse_checkout_init_cone(&self) -> Result<(), GitRepositoryError> {
        self.set_local_config_value("core.sparseCheckout", "true")?;
        self.set_local_config_value("core.sparseCheckoutCone", "true")?;

        let info_path = self._repository.path().join("info");
        std::fs::create_dir_all(&info_path).map_err(|error| {
            sparse_checkout_file_error(&info_path, "create sparse-checkout directory", error)
        })?;
        let sparse_checkout_path = info_path.join("sparse-checkout");
        std::fs::write(&sparse_checkout_path, sparse_checkout_patterns(&[])).map_err(|error| {
            sparse_checkout_file_error(&sparse_checkout_path, "write sparse-checkout file", error)
        })?;
        Ok(())
    }

    pub fn sparse_checkout_set_cone(&self, paths: &[&str]) -> Result<(), GitRepositoryError> {
        let paths = validate_sparse_checkout_paths(paths)?;
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Head(error_details(error))
            }
        })?;
        let target = head.target().ok_or_else(unborn_commit_head_error)?;
        let commit = self.commit_start(target)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let entries = index.iter().collect::<Vec<_>>();

        let mut checkout_index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for entry in &entries {
            if sparse_checkout_entry_selected(&entry.path, &paths) {
                checkout_index
                    .add(entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }

        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        checkout.update_index(false);
        self._repository
            .checkout_index(Some(&mut checkout_index), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;

        for mut entry in entries {
            if sparse_checkout_entry_selected(&entry.path, &paths) {
                entry.flags_extended &= !git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
                entry.flags &= !git2::IndexEntryFlag::EXTENDED.bits();
            } else {
                entry.flags |= git2::IndexEntryFlag::EXTENDED.bits();
                entry.flags_extended |= git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
            }
            index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

        let sparse_checkout_path = self._repository.path().join("info").join("sparse-checkout");
        std::fs::write(&sparse_checkout_path, sparse_checkout_patterns(&paths)).map_err(
            |error| {
                sparse_checkout_file_error(
                    &sparse_checkout_path,
                    "write sparse-checkout file",
                    error,
                )
            },
        )?;
        Ok(())
    }
}
