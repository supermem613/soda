use super::index_and_commit::OwnedReferenceTransaction;
use super::*;
use std::fs;

pub(crate) fn reserved_soda_path(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(crate::workspace_paths::is_reserved_soda_component)
}

struct SavedFile {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
    permissions: Option<fs::Permissions>,
    missing_parents: Vec<PathBuf>,
}

fn unix_permissions_mode(permissions: &fs::Permissions) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(permissions.mode())
    }
    #[cfg(not(unix))]
    {
        let _ = permissions;
        None
    }
}

impl GitRepository {
    pub(crate) fn reserved_soda_paths_at(
        &self,
        commit: Oid,
    ) -> Result<Vec<String>, GitRepositoryError> {
        Ok(self
            .list_tree(commit)?
            .into_iter()
            .filter(|entry| {
                entry.kind != Some(git2::ObjectType::Tree) && reserved_soda_path(&entry.path)
            })
            .map(|entry| entry.path)
            .collect())
    }

    pub(crate) fn tree_without_reserved_soda_metadata(
        &self,
        commit: Oid,
    ) -> Result<Oid, GitRepositoryError> {
        let tree = self
            .commit_start(commit)?
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        remove_reserved_index_entries(&mut index)?;
        index
            .write_tree_to(&self._repository)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub(crate) fn partial_finish_paths(
        &self,
        base: Oid,
        fold: Oid,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let paths = self
            .diff_commits(base, fold)?
            .into_iter()
            .flat_map(|entry| entry.old_path.into_iter().chain(entry.new_path))
            .filter(|path| !reserved_soda_path(path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        self.capture_partial_finish_files(base, fold, &paths)?;
        Ok(paths)
    }

    fn capture_partial_finish_files(
        &self,
        base: Oid,
        fold: Oid,
        paths: &[String],
    ) -> Result<Vec<SavedFile>, GitRepositoryError> {
        let root = self
            .info
            .worktree
            .as_deref()
            .ok_or_else(|| index_input_error("finish recovery requires a worktree"))?;
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if index.has_conflicts() || self.sparse_reset_selection(fold)?.is_some() {
            return Err(index_input_error(
                "finish recovery requires a non-conflicted, non-sparse index",
            ));
        }
        let filemode_enabled = self.core_filemode_enabled()?;
        let mut saved = Vec::new();
        for path in paths {
            let relative = Path::new(path);
            validate_repository_relative_path(relative)?;
            let before = self.tree_path(base, relative)?;
            let after = self.tree_path(fold, relative)?;
            if before
                .iter()
                .chain(after.iter())
                .any(|entry| !matches!(entry.mode, 0o100644 | 0o100755))
            {
                return Err(index_input_error(&format!(
                    "finish recovery requires regular file changes: {path}"
                )));
            }
            let staged = index.get_path(relative, 0);
            if staged.as_ref().is_some_and(|entry| {
                entry.flags & git2::IndexEntryFlag::VALID.bits() != 0 || entry.flags_extended != 0
            }) {
                return Err(index_input_error(&format!(
                    "finish recovery refuses special index flags: {path}"
                )));
            }
            let matches_index = |entry: &Option<GitTreeEntry>| {
                staged.as_ref().map(|value| (value.id, value.mode))
                    == entry.as_ref().map(|value| (value.oid, value.mode as u32))
            };
            if !matches_index(&before) && !matches_index(&after) {
                return Err(index_input_error(&format!(
                    "finish recovery would overwrite staged user changes: {path}"
                )));
            }
            let mut missing_parents = Vec::new();
            for ancestor in relative
                .ancestors()
                .skip(1)
                .filter(|path| !path.as_os_str().is_empty())
            {
                match fs::symlink_metadata(root.join(ancestor)) {
                    Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        missing_parents.push(ancestor.to_path_buf());
                    }
                    _ => {
                        return Err(index_input_error(&format!(
                            "unsafe finish recovery parent: {}",
                            ancestor.display()
                        )))
                    }
                }
            }
            let (bytes, permissions) = match fs::symlink_metadata(root.join(relative)) {
                Ok(meta)
                    if meta.is_file()
                        && !meta.file_type().is_symlink()
                        && !meta.permissions().readonly() =>
                {
                    let bytes = fs::read(root.join(relative))
                        .map_err(|error| index_input_error(&format!("read {path}: {error}")))?;
                    (Some(bytes), Some(meta.permissions()))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
                _ => {
                    return Err(index_input_error(&format!(
                        "unsafe or read-only finish recovery file: {path}"
                    )))
                }
            };
            let clean = bytes
                .as_deref()
                .map(|bytes| self.clean_worktree_form(relative, bytes))
                .transpose()?;
            let matches_disk = |entry: &Option<GitTreeEntry>| -> Result<bool, GitRepositoryError> {
                Ok(match (clean.as_deref(), entry) {
                    (None, None) => true,
                    (Some(bytes), Some(entry)) => {
                        let executable = permissions
                            .as_ref()
                            .and_then(unix_permissions_mode)
                            .unwrap_or(0)
                            & 0o111
                            != 0;
                        bytes == self.read_blob(entry.oid)?
                            && (!filemode_enabled || executable == (entry.mode & 0o111 != 0))
                    }
                    _ => false,
                })
            };
            if !matches_disk(&before)? && !matches_disk(&after)? {
                return Err(index_input_error(&format!(
                    "finish recovery would overwrite user changes: {path}"
                )));
            }
            saved.push(SavedFile {
                path: relative.to_path_buf(),
                bytes,
                permissions,
                missing_parents,
            });
        }
        Ok(saved)
    }

    pub(crate) fn recover_partial_finish_checkout(
        &self,
        reference: &str,
        expected: Oid,
        target: Oid,
        base: Oid,
        fold: Oid,
    ) -> Result<PathBuf, GitRepositoryError> {
        let mut transaction = OwnedReferenceTransaction::new(self)?;
        transaction.lock_ref("HEAD", GitRepositoryError::Head)?;
        transaction.lock_ref(reference, GitRepositoryError::Reference)?;
        if self.resolve_reference(reference)?.target != Some(expected)
            || self.head_commit()? != expected
        {
            return Err(index_input_error(
                "HEAD or origin changed before finish recovery",
            ));
        }
        transaction.set_target(
            reference,
            target,
            None,
            "recover partial sidequest finish",
            GitRepositoryError::Reference,
        )?;
        if self.info.detached {
            transaction.set_target(
                "HEAD",
                target,
                None,
                "recover partial sidequest finish",
                GitRepositoryError::Head,
            )?;
        } else if self.info.head_name.as_deref() != Some(reference) {
            return Err(index_input_error(
                "finish recovery must run on the recorded origin ref",
            ));
        }
        let paths = self.partial_finish_paths(base, fold)?;
        let root = self
            .info
            .worktree
            .as_deref()
            .ok_or_else(|| index_input_error("finish recovery requires a worktree"))?;
        let backup = self._repository.path().join(format!(
            "sidequest-finish-recovery-{}.json",
            uuid::Uuid::new_v4()
        ));
        let mut saved = Vec::new();
        let mut original_index = Vec::new();
        let mut checkout_started = false;
        let edited = self.with_index_transaction(|| {
            saved = self.capture_partial_finish_files(base, fold, &paths)?;
            original_index = fs::read(self._repository.path().join("index"))
                .map_err(|error| index_input_error(&format!("read original recovery index: {error}")))?;
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&backup)
                .map_err(|error| index_input_error(&format!("create recovery backup: {error}")))?;
            let record = serde_json::json!({
                "version": 1, "reference": reference, "before": expected.to_string(), "after": target.to_string(),
                "index": original_index,
                "files": saved.iter().map(|file| serde_json::json!({
                    "path": file.path, "bytes": file.bytes, "missingParents": file.missing_parents,
                    "readOnly": file.permissions.as_ref().map(fs::Permissions::readonly),
                    "unixMode": file.permissions.as_ref().and_then(unix_permissions_mode),
                })).collect::<Vec<_>>()
            });
            serde_json::to_writer(&mut file, &record).map_err(|error| index_input_error(&format!("write recovery backup: {error}")))?;
            file.sync_all().map_err(|error| index_input_error(&format!("sync recovery backup: {error}")))?;
            checkout_started = true;
            let scopes = paths.iter().map(Path::new).collect::<Vec<_>>();
            if !scopes.is_empty() {
                self.materialize_checkout_locked_scopes(target, &scopes, Some(target), None, false)?;
            }
            let mut index = self._repository.index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            remove_reserved_index_entries(&mut index)?;
            index.write().map_err(|error| GitRepositoryError::Index(error_details(error)))
        });
        let published_index = edited.is_ok();
        let result = edited.and_then(|()| {
            #[cfg(test)]
            if take_test_fail_ref_commit() {
                return Err(index_input_error("injected finish recovery ref failure"));
            }
            transaction.commit(GitRepositoryError::Reference)
        });
        if let Err(error) = result {
            if checkout_started {
                let rollback = restore_saved_files(root, &saved).and_then(|()| {
                    if published_index {
                        write_index_transaction(self._repository.path(), |temporary, _| {
                            fs::write(temporary, &original_index).map_err(|error| {
                                index_input_error(&format!("restore recovery index: {error}"))
                            })
                        })?;
                    }
                    self._repository
                        .index()
                        .and_then(|mut index| index.read(true))
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    Ok::<(), GitRepositoryError>(())
                });
                if let Err(rollback) = rollback {
                    return Err(index_input_error(&format!(
                        "{error}; rollback failed: {rollback}; backup: {}",
                        backup.display()
                    )));
                }
            }
            return Err(index_input_error(&format!(
                "{error}; recovery backup: {}",
                backup.display()
            )));
        }
        Ok(backup)
    }
}

fn remove_reserved_index_entries(index: &mut git2::Index) -> Result<(), GitRepositoryError> {
    let paths = index
        .iter()
        .map(|entry| String::from_utf8(entry.path).map_err(|_| GitRepositoryError::NonUtf8Path))
        .collect::<Result<Vec<_>, _>>()?;
    for path in paths.into_iter().filter(|path| reserved_soda_path(path)) {
        index
            .remove_path(Path::new(&path))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
    }
    Ok(())
}

fn restore_saved_files(root: &Path, saved: &[SavedFile]) -> Result<(), GitRepositoryError> {
    for file in saved.iter().rev() {
        let path = root.join(&file.path);
        match &file.bytes {
            Some(bytes) => {
                fs::write(&path, bytes).map_err(|error| {
                    index_input_error(&format!("restore {}: {error}", path.display()))
                })?;
                if let Some(permissions) = &file.permissions {
                    fs::set_permissions(&path, permissions.clone()).map_err(|error| {
                        index_input_error(&format!(
                            "restore permissions {}: {error}",
                            path.display()
                        ))
                    })?;
                }
            }
            None => match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(index_input_error(&format!(
                        "remove recovery file {}: {error}",
                        path.display()
                    )))
                }
            },
        }
    }
    let parents = saved
        .iter()
        .flat_map(|file| file.missing_parents.iter())
        .collect::<BTreeSet<_>>();
    for parent in parents.into_iter().rev() {
        match fs::remove_dir(root.join(parent)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(index_input_error(&format!(
                    "remove recovery directory {}: {error}",
                    parent.display()
                )))
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "reserved_recovery_tests.rs"]
mod tests;
