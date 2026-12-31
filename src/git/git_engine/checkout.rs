use super::index_and_commit::OwnedReferenceTransaction;
use super::*;
use std::collections::{HashMap, HashSet};

pub(super) fn collect_path_ancestors(paths: impl IntoIterator<Item = PathBuf>) -> HashSet<PathBuf> {
    let mut ancestors = HashSet::new();
    for path in paths {
        let mut cursor: Option<&Path> = Some(path.as_path());
        while let Some(current) = cursor {
            if current.as_os_str().is_empty() {
                break;
            }
            if !ancestors.insert(current.to_path_buf()) {
                break;
            }
            cursor = current.parent();
        }
    }
    ancestors
}

pub(super) fn materialization_remove_batch(
    preparation: &Repository,
    tree: &git2::Tree<'_>,
    root: &Path,
    paths: &[&Path],
) -> Result<(), GitRepositoryError> {
    let _sample = crate::perf::sample("git:checkout");
    let mut existing = Vec::new();
    for &path in paths {
        match std::fs::symlink_metadata(root.join(path)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(worktree_file_error(path, error)),
            Ok(_) => existing.push(path),
        }
    }
    if existing.is_empty() {
        return Ok(());
    }
    let mut options = CheckoutBuilder::new();
    options
        .force()
        .disable_filters(true)
        .update_index(false)
        .refresh(false)
        .disable_pathspec_match(true)
        .remove_untracked(true);
    for &path in &existing {
        options.path(path);
    }
    preparation
        .checkout_tree(tree.as_object(), Some(&mut options))
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
    for path in existing {
        match std::fs::symlink_metadata(root.join(path)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(worktree_file_error(path, error)),
            Ok(_) => {
                return Err(GitRepositoryError::Head(GitErrorDetails {
                    code: "CheckoutPreparation".to_owned(),
                    message: format!("native checkout did not remove {}", path.display()),
                }));
            }
        }
    }
    Ok(())
}

impl GitRepository {
    pub fn update_reference_cas(
        &self,
        name: &str,
        new_target: Oid,
        expected_old: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let _sample = crate::perf::sample("git:update-ref");
        let reference_name = cas_reference_name(name)?;
        let target = self
            ._repository
            .find_object(new_target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_target_error(new_target)
                } else {
                    invalid_reference_target_error(new_target, error.message())
                }
            })?;
        if target.kind() != Some(git2::ObjectType::Commit) {
            return Err(invalid_reference_target_error(
                new_target,
                "object is not a commit",
            ));
        }

        let reference = match expected_old {
            Some(expected_old) => self
                ._repository
                .reference_matching(
                    &reference_name,
                    new_target,
                    true,
                    expected_old,
                    "compare-and-swap reference update",
                )
                .map_err(|error| map_reference_cas_error(&reference_name, error))?,
            None => self
                ._repository
                .reference(
                    &reference_name,
                    new_target,
                    false,
                    "create absent reference",
                )
                .map_err(|error| map_reference_cas_error(&reference_name, error))?,
        };
        reference_value(&reference, reference_name)
    }

    pub fn update_reference(
        &self,
        name: &str,
        new_target: Oid,
    ) -> Result<GitReference, GitRepositoryError> {
        let validated_name = cas_reference_name(name)?;
        let target = self
            ._repository
            .find_object(new_target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_target_error(new_target)
                } else {
                    invalid_reference_target_error(new_target, error.message())
                }
            })?;
        if target.kind() != Some(git2::ObjectType::Commit) {
            return Err(invalid_reference_target_error(
                new_target,
                "object is not a commit",
            ));
        }

        let direct_name = match self._repository.find_reference(&validated_name) {
            Ok(reference) => {
                let resolved = reference
                    .resolve()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                reference_name(&resolved)?
            }
            Err(error) if error.code() == ErrorCode::NotFound => validated_name.clone(),
            Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
        };
        let reference = self
            ._repository
            .reference(
                &direct_name,
                new_target,
                true,
                "replace dereferenced reference",
            )
            .map_err(|error| map_reference_cas_error(&direct_name, error))?;
        reference_value(&reference, direct_name)
    }

    pub fn update_reference_no_deref(
        &self,
        name: &str,
        new_target: Oid,
        expected_old: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let _sample = crate::perf::sample("git:update-ref");
        let reference_name = cas_reference_name(name)?;
        let target = self
            ._repository
            .find_object(new_target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_target_error(new_target)
                } else {
                    invalid_reference_target_error(new_target, error.message())
                }
            })?;
        if target.kind() != Some(git2::ObjectType::Commit) {
            return Err(invalid_reference_target_error(
                new_target,
                "object is not a commit",
            ));
        }

        let reference = match expected_old {
            Some(expected_old) => {
                let current =
                    self._repository
                        .find_reference(&reference_name)
                        .map_err(|error| {
                            if error.code() == ErrorCode::NotFound {
                                missing_reference_error(&reference_name)
                            } else {
                                GitRepositoryError::Reference(error_details(error))
                            }
                        })?;
                let current_target = current
                    .resolve()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                    .target()
                    .ok_or_else(|| {
                        invalid_reference_target_error(
                            expected_old,
                            "reference has no resolved commit target",
                        )
                    })?;
                if current_target != expected_old {
                    return Err(stale_reference_error(&reference_name));
                }
                self._repository
                    .reference_matching(
                        &reference_name,
                        new_target,
                        true,
                        expected_old,
                        "compare-and-swap no-deref reference update",
                    )
                    .map_err(|error| map_reference_cas_error(&reference_name, error))?
            }
            None => self
                ._repository
                .reference(
                    &reference_name,
                    new_target,
                    true,
                    "replace no-deref reference",
                )
                .map_err(|error| map_reference_cas_error(&reference_name, error))?,
        };
        reference_value(&reference, reference_name)
    }

    pub fn create_lightweight_tag(
        &self,
        name: &str,
        target: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = tag_reference_name(name)?;
        let target = match target {
            Some(target) => target,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_head_error)?
            }
        };

        let reference = self
            ._repository
            .reference(
                &reference_name,
                target,
                false,
                "create lightweight tag reference",
            )
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    duplicate_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference_value(&reference, reference_name)
    }

    pub fn create_annotated_tag(
        &self,
        name: &str,
        target: Option<Oid>,
        signature: &TagSignature,
        message: &str,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = tag_reference_name(name)?;
        let target = match target {
            Some(target) => target,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_head_error)?
            }
        };
        let target = self
            ._repository
            .find_object(target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_tag_target_error(target)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let tagger = Signature::new(
            &signature.name,
            &signature.email,
            &Time::new(signature.timestamp_seconds, signature.offset_minutes),
        )
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let tag_oid = self
            ._repository
            .tag(name, &target, &tagger, message, false)
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    duplicate_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if reference.target() != Some(tag_oid) {
            return Err(GitRepositoryError::Reference(GitErrorDetails {
                code: "ReferenceTargetMismatch".to_owned(),
                message: format!("created tag reference has unexpected target: {reference_name}"),
            }));
        }
        reference_value(&reference, reference_name)
    }

    pub fn delete_tag(&self, name: &str) -> Result<(), GitRepositoryError> {
        let reference_name = tag_reference_name(name)?;
        let mut reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference
            .delete()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(())
    }

    pub fn delete_lightweight_tag(&self, name: &str) -> Result<(), GitRepositoryError> {
        self.delete_tag(name)
    }

    pub fn create_local_branch(
        &self,
        name: &str,
        target: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let target = match target {
            Some(target) => target,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_branch_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_branch_head_error)?
            }
        };
        self._repository.find_commit(target).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_branch_target_error(target)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;

        let reference = self
            ._repository
            .reference(
                &reference_name,
                target,
                false,
                "create local branch reference",
            )
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    duplicate_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference_value(&reference, reference_name)
    }

    pub fn fast_forward_local_branch(
        &self,
        name: &str,
        target: Oid,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let current = reference.target().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "InvalidReferenceTarget".to_owned(),
                message: format!("local branch has no direct commit target: {reference_name}"),
            })
        })?;
        self.commit_start(current)?;
        self.commit_start(target)?;
        if current != target
            && !self
                ._repository
                .graph_descendant_of(target, current)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
        {
            return Err(fast_forward_required_error(
                &reference_name,
                current,
                target,
            ));
        }
        self.update_reference_cas(&reference_name, target, Some(current))
    }

    pub fn delete_local_branch(&self, name: &str) -> Result<(), GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let mut reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference
            .delete()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(())
    }

    pub fn reset_hard(&self, target: Oid) -> Result<(), GitRepositoryError> {
        let commit = self.commit_start(target)?;
        let sparse = self.sparse_reset_selection(target)?;
        self.materialize_checkout_selected(target, Path::new(""), Some(target), sparse.as_ref())?;
        self._repository
            .reset(commit.as_object(), ResetType::Mixed, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        if let Some(selected) = sparse {
            let mut index = self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let entries: Vec<_> = index.iter().collect();
            for mut entry in entries {
                if !selected.contains(&materialization_path(&entry)?) {
                    entry.flags |= git2::IndexEntryFlag::EXTENDED.bits();
                    entry.flags_extended |= git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        Ok(())
    }

    pub(super) fn sparse_reset_selection(
        &self,
        target: Oid,
    ) -> Result<Option<BTreeSet<PathBuf>>, GitRepositoryError> {
        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let boolean = |key| match config.get_bool(key) {
            Ok(value) => Ok(value),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
            Err(error) => Err(GitRepositoryError::Reference(error_details(error))),
        };
        if !boolean("core.sparseCheckout")? {
            return Ok(None);
        }
        let path = self._repository.path().join("info").join("sparse-checkout");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(sparse_checkout_file_error(
                    &path,
                    "read sparse-checkout file",
                    error,
                ));
            }
        };
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let mut patterns = Vec::new();
        for mut line in bytes.split(|byte| *byte == b'\n') {
            line = line.strip_suffix(b"\r").unwrap_or(line);
            while line.last() == Some(&b' ') {
                let escapes = line[..line.len() - 1]
                    .iter()
                    .rev()
                    .take_while(|byte| **byte == b'\\')
                    .count();
                if escapes % 2 != 0 {
                    break;
                }
                line = &line[..line.len() - 1];
            }
            if line.first() == Some(&b'#') {
                continue;
            }
            if let Some(pattern) = gix_glob::Pattern::from_bytes(line) {
                patterns.push(pattern);
            }
        }
        let case = if boolean("core.ignoreCase")? {
            gix_glob::pattern::Case::Fold
        } else {
            gix_glob::pattern::Case::Sensitive
        };
        let tree = self
            .commit_start(target)?
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut selected = BTreeSet::new();
        for entry in index.iter() {
            if sparse_reset_path_selected(&entry.path, entry.mode, &patterns, case) {
                selected.insert(materialization_path(&entry)?);
            }
        }
        Ok(Some(selected))
    }

    pub fn rebase_abort(&self) -> Result<(), GitRepositoryError> {
        let mut rebase = self
            ._repository
            .open_rebase(None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        rebase
            .abort()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub(crate) fn replay_source(&self, id: Oid) -> Result<GitCommit, GitRepositoryError> {
        let commit = self.commit_start(id)?;
        let header = commit.raw_header_bytes();
        if header
            .split(|byte| *byte == b'\n')
            .any(|line| line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 "))
        {
            return Err(index_input_error(&format!(
                "cannot rebase signed commit {id}"
            )));
        }
        commit_value(&commit)
    }

    pub(crate) fn replay_resolution_tree(
        &self,
        tree: Oid,
        paths: &[String],
    ) -> Result<Oid, GitRepositoryError> {
        // Intermediate commits must not publish an index ahead of the original child HEAD.
        self.with_discarded_index(|| {
            self.stage_resolved_paths(paths)?;
            self.write_tree_with_index_paths(tree, paths)
        })
    }

    pub fn rebase_onto(
        &self,
        new_base: Oid,
        old_base: Oid,
        branch: &str,
    ) -> Result<(), GitRepositoryError> {
        self.require_commit_allowed()?;
        self.commit_start(new_base)?;
        self.commit_start(old_base)?;

        let branch_reference = if branch == "HEAD" {
            self._repository
                .find_reference("HEAD")
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?
        } else {
            let reference_name = local_branch_reference_name(branch)?;
            self._repository
                .find_reference(&reference_name)
                .map_err(|error| {
                    if error.code() == ErrorCode::NotFound {
                        missing_reference_error(&reference_name)
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?
        };
        let branch_annotated = self
            ._repository
            .reference_to_annotated_commit(&branch_reference)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let upstream_annotated = self
            ._repository
            .find_annotated_commit(old_base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let onto_annotated = self
            ._repository
            .find_annotated_commit(new_base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let mut rebase = self
            ._repository
            .rebase(
                Some(&branch_annotated),
                Some(&upstream_annotated),
                Some(&onto_annotated),
                None,
            )
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        while let Some(operation) = rebase.next() {
            let operation =
                operation.map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(operation.id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let message = commit_text(commit.id(), "message", commit.message_bytes())?;
            let author = commit.author();
            let committer = commit.committer();
            self.require_commit_allowed()?;
            rebase
                .commit(Some(&author), &committer, Some(&message))
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        }
        rebase
            .finish(None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn merge_ff_only(&self, target: Oid) -> Result<(), GitRepositoryError> {
        let target_commit = self.commit_start(target)?;
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        let current = head.target().ok_or_else(unborn_commit_head_error)?;
        self.commit_start(current)?;

        if current == target {
            return Ok(());
        }
        if !self
            ._repository
            .graph_descendant_of(target, current)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
        {
            return Err(fast_forward_required_error("HEAD", current, target));
        }

        self.checkout_clean_admission()?;
        self.materialize_checkout(target, Path::new(""), Some(target))?;
        self._repository
            .reset(target_commit.as_object(), ResetType::Mixed, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn checkout_detached(&self, target: Oid) -> Result<(), GitRepositoryError> {
        self.commit_start(target)?;
        self.checkout_clean_admission()?;
        self.materialize_checkout(target, Path::new(""), Some(target))?;
        self._repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    /// Checks out a detached commit when the caller has already verified the worktree is clean,
    /// allowing `materialize_checkout_locked` to take the O(changed files) clean-diff fast path.
    pub fn checkout_detached_verified_clean(&self, target: Oid) -> Result<(), GitRepositoryError> {
        self.commit_start(target)?;
        self.with_index_transaction(|| {
            self.materialize_checkout_locked(target, Path::new(""), Some(target), None, true)
        })?;
        self._repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    /// Checks out a batch of repository-relative paths at `target` in one index transaction.
    pub fn checkout_paths_at<P: AsRef<Path>>(
        &self,
        target: Oid,
        paths: &[P],
    ) -> Result<(), GitRepositoryError> {
        self.materialize_paths_at(target, paths, true)
    }

    /// Writes a batch of paths at `target` to the worktree and leaves the repository index as it is.
    pub(crate) fn restore_worktree_paths_at<P: AsRef<Path>>(
        &self,
        target: Oid,
        paths: &[P],
    ) -> Result<(), GitRepositoryError> {
        self.materialize_paths_at(target, paths, false)
    }

    fn materialize_paths_at<P: AsRef<Path>>(
        &self,
        target: Oid,
        paths: &[P],
        publish_index: bool,
    ) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:checkout");
        if paths.is_empty() {
            return Ok(());
        }
        let mut validated = Vec::with_capacity(paths.len());
        for path in paths {
            let path = path.as_ref();
            validate_repository_relative_path(path)?;
            validated.push(path);
        }
        self.commit_start(target)?;
        let materialize = || {
            let root = self
                .info
                .worktree
                .as_deref()
                .ok_or_else(|| index_input_error("checkout requires a working tree"))?;
            let native = &self._repository;
            let original = native
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let tree = native
                .find_commit(target)
                .and_then(|commit| commit.tree())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if self.try_materialize_scoped_paths_locked(root, &original, &tree, &validated)? {
                return Ok(());
            }
            self.materialize_checkout_locked_scopes(target, &validated, None, None, false)
        };
        if publish_index {
            self.with_index_transaction(materialize)
        } else {
            self.with_discarded_index(materialize)
        }
    }

    /// Runs a checkout against a private copy of the index, then drops the copy.
    /// WHY: Checkout code records every written path in its index. Publishing that record would
    /// stage the paths, and Soda would then back up the index and unstage them again.
    fn with_discarded_index<T>(
        &self,
        operation: impl FnOnce() -> Result<T, GitRepositoryError>,
    ) -> Result<T, GitRepositoryError> {
        let index_error = |error| GitRepositoryError::Index(error_details(error));
        let mut original = self._repository.index().map_err(index_error)?;
        let git_dir = self._repository.path();
        let directory = git_dir.join(format!("index.doctor-{}.tmp", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).map_err(|error| index_file_error(&directory, error))?;
        let private_index = directory.join("index");
        let result = (|| {
            match std::fs::copy(git_dir.join("index"), &private_index) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(index_file_error(&private_index, error)),
            }
            let mut private = git2::Index::open(&private_index).map_err(index_error)?;
            self._repository
                .set_index(&mut private)
                .map_err(index_error)?;
            let edited = operation();
            let restored = self
                ._repository
                .set_index(&mut original)
                .map_err(index_error);
            let value = edited?;
            restored?;
            Ok(value)
        })();
        let cleanup = std::fs::remove_dir_all(&directory)
            .map_err(|error| index_file_error(&directory, error));
        let value = result?;
        cleanup?;
        Ok(value)
    }

    pub fn set_head_detached(&self, target: Oid) -> Result<(), GitRepositoryError> {
        self.commit_start(target)?;
        self._repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))
    }

    pub fn attach_branch(&self, name: &str, expected: Oid) -> Result<(), GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let mut transaction = OwnedReferenceTransaction::new(self)?;
        transaction.lock_ref("HEAD", GitRepositoryError::Head)?;
        transaction.lock_ref(&reference_name, GitRepositoryError::Reference)?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if reference.target() != Some(expected) {
            return Err(GitRepositoryError::Head(GitErrorDetails {
                code: "BranchTipMismatch".to_owned(),
                message: format!("local branch {name} does not point to {expected}"),
            }));
        }
        if self.head_commit()? != expected {
            return Err(GitRepositoryError::Head(GitErrorDetails {
                code: "HeadTipMismatch".to_owned(),
                message: format!("HEAD no longer points to {expected}"),
            }));
        }
        transaction.set_symbolic_target(
            "HEAD",
            &reference_name,
            None,
            "reattach local branch",
            GitRepositoryError::Head,
        )?;
        transaction.commit(GitRepositoryError::Head)
    }

    pub fn checkout_path<P: AsRef<Path>>(
        &self,
        target: Oid,
        path: P,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let commit = self.commit_start(target)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        match tree.get_path(path) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(missing_checkout_path_error(path));
            }
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        }

        self.materialize_checkout(target, path, None)
    }

    #[cfg(test)]
    pub(super) fn checkout_conversion(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
    ) -> Result<CheckoutConversion, GitRepositoryError> {
        let mut cache = CheckoutConversionCache::load(self, flags, false)?;
        self.checkout_conversion_cached(path, flags, &mut cache)
    }

    pub(super) fn checkout_conversion_cached(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
        cache: &mut CheckoutConversionCache,
    ) -> Result<CheckoutConversion, GitRepositoryError> {
        cache.resolve_conversion(self, path, flags)
    }

    pub(super) fn checkout_clean_admission(&self) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:diff-worktree");
        let admission = Self::discover(&self.info.git_dir)?;
        let odb = admission
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        // Clean admission must not persist a dirty buffer through blob_writer.
        let _memory = odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let fast_repo = admission.open_fast_clean_status_repository()?;
        let diff_repo = fast_repo.as_ref().unwrap_or(&admission._repository);
        let diff_index = if fast_repo.is_some() {
            Some(
                diff_repo
                    .index()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?,
            )
        } else {
            None
        };
        let scan = crate::perf::sample("git:scan-worktree");
        let diff = diff_repo
            .diff_index_to_workdir(diff_index.as_ref(), None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        drop(scan);
        crate::perf::event("git:changed-files", diff.deltas().len());
        let _check = crate::perf::sample("git:check-changed-files");
        let mut clean_session = trees_and_blobs::WorktreeCleanSession::new(&admission);
        for delta in diff.deltas() {
            if delta.status() != git2::Delta::Modified
                || !matches!(
                    delta.new_file().mode(),
                    git2::FileMode::Blob | git2::FileMode::BlobExecutable
                )
            {
                continue;
            }
            let path = delta
                .new_file()
                .path()
                .map(Path::to_path_buf)
                .ok_or_else(|| index_input_error("checkout admission path is missing"))?;
            let bytes = admission
                .read_worktree_bytes(&path)?
                .ok_or_else(|| index_input_error("checkout admission path disappeared"))?;
            clean_session.clean_worktree_form(&path, &bytes)?;
        }
        clean_session.finish()?;
        Ok(())
    }

    pub(crate) fn ensure_clean_worktree_for_checkout(
        &self,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let entries = self.worktree_status_for_checkout_admission()?;
        let dirty = self.blocking_paths(entries, Some(target))?;
        if dirty.is_empty() {
            Ok(())
        } else {
            Err(GitRepositoryError::Head(GitErrorDetails {
                code: "DirtyWorktree".to_owned(),
                message: format!(
                    "opened or modified files block checkout: {}",
                    dirty.join(", ")
                ),
            }))
        }
    }

    pub(super) fn materialize_checkout(
        &self,
        target: Oid,
        scope: &Path,
        attribute_commit: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        self.materialize_checkout_selected(target, scope, attribute_commit, None)
    }

    pub(super) fn materialize_checkout_selected(
        &self,
        target: Oid,
        scope: &Path,
        attribute_commit: Option<Oid>,
        sparse: Option<&BTreeSet<PathBuf>>,
    ) -> Result<(), GitRepositoryError> {
        self.with_index_transaction(|| {
            self.materialize_checkout_locked(target, scope, attribute_commit, sparse, false)
        })
    }

    pub(super) fn materialize_checkout_locked(
        &self,
        target: Oid,
        scope: &Path,
        attribute_commit: Option<Oid>,
        sparse: Option<&BTreeSet<PathBuf>>,
        worktree_verified_clean: bool,
    ) -> Result<(), GitRepositoryError> {
        self.materialize_checkout_locked_scopes(
            target,
            &[scope],
            attribute_commit,
            sparse,
            worktree_verified_clean,
        )
    }

    pub(super) fn materialize_checkout_locked_scopes(
        &self,
        target: Oid,
        scopes: &[&Path],
        attribute_commit: Option<Oid>,
        sparse: Option<&BTreeSet<PathBuf>>,
        worktree_verified_clean: bool,
    ) -> Result<(), GitRepositoryError> {
        let mut phases = crate::perf::Steps::start("checkout:plan");
        let full_scope =
            scopes.is_empty() || scopes.iter().any(|scope| scope.as_os_str().is_empty());
        let exact_scopes: HashSet<&Path> = if full_scope {
            HashSet::new()
        } else {
            scopes.iter().copied().collect()
        };
        let root = self
            .info
            .worktree
            .as_deref()
            .ok_or_else(|| index_input_error("checkout requires a working tree"))?;
        let native = &self._repository;
        let original = native
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let tree = native
            .find_commit(target)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if worktree_verified_clean
            && sparse.is_none()
            && full_scope
            && self.try_materialize_clean_diff_locked(
                root,
                &original,
                target,
                &tree,
                attribute_commit,
            )?
        {
            return Ok(());
        }
        let mut target_index = materialization_scratch(&original, None)?;
        target_index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for mut entry in target_index
            .iter()
            .filter(|entry| entry.flags & git2::IndexEntryFlag::VALID.bits() != 0)
            .collect::<Vec<_>>()
        {
            entry.flags &= !git2::IndexEntryFlag::VALID.bits();
            target_index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        let attributes_owned = match attribute_commit {
            Some(commit) => Some(self.checkout_form_reader_at(commit)?),
            None => None,
        };
        let attributes = attributes_owned.as_ref().unwrap_or(self);
        let attribute_flags = if attribute_commit.is_some() {
            AttrCheckFlags::INDEX_ONLY
        } else {
            AttrCheckFlags::default()
        };
        let mut conversion_cache =
            CheckoutConversionCache::load(attributes, attribute_flags, false)?;
        // Resolve all source policies before a selected .gitattributes can change.
        let mut leaves = Vec::new();
        let mut blockers = BTreeSet::new();
        let mut sparse_index = if let Some(selected) = sparse {
            let mut index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in target_index.iter() {
                if selected.contains(&materialization_path(&entry)?) {
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            Some(index)
        } else {
            None
        };
        /* WHY: When the worktree is already verified clean under index.lock, unchanged stage-0
        regular blobs with identical (path, oid, mode) and no case collisions already match disk.
        Skip libgit2 checkout_index dry-run to avoid hashing stale stat caches or re-smudging. */
        let mut skipped_unchanged: HashSet<Vec<u8>> = HashSet::new();
        let mut changed_index = if worktree_verified_clean && sparse.is_none() && full_scope {
            let mut original_clean: HashMap<Vec<u8>, (Oid, u32)> =
                HashMap::with_capacity(original.len());
            let mut folded_counts: HashMap<String, usize> = HashMap::with_capacity(original.len());
            for entry in original.iter() {
                if let Ok(path) = std::str::from_utf8(&entry.path) {
                    *folded_counts.entry(path.to_lowercase()).or_insert(0) += 1;
                }
                if entry.flags & (0x3000 | git2::IndexEntryFlag::VALID.bits()) == 0
                    && entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()
                        == 0
                    && matches!(entry.mode, 0o100644 | 0o100755)
                {
                    original_clean.insert(entry.path, (entry.id, entry.mode));
                }
            }
            for entry in target_index.iter() {
                if !original_clean.contains_key(&entry.path) {
                    if let Ok(path) = std::str::from_utf8(&entry.path) {
                        *folded_counts.entry(path.to_lowercase()).or_insert(0) += 1;
                    }
                }
            }
            let mut filtered = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in target_index.iter() {
                let path_str = std::str::from_utf8(&entry.path).ok();
                let is_sd = path_str.is_some_and(|path| {
                    path == ".sd" || path.starts_with(".sd/") || path.starts_with(".sd\\")
                });
                let collides = path_str
                    .and_then(|path| folded_counts.get(&path.to_lowercase()).copied())
                    .is_none_or(|count| count > 1);
                let unchanged = !is_sd
                    && !collides
                    && matches!(entry.mode, 0o100644 | 0o100755)
                    && original_clean
                        .get(&entry.path)
                        .is_some_and(|&(oid, mode)| oid == entry.id && mode == entry.mode);
                if unchanged {
                    skipped_unchanged.insert(entry.path);
                } else {
                    filtered
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            Some(filtered)
        } else {
            None
        };
        let selection = materialization_batch_selection_scopes(
            native,
            sparse_index
                .as_mut()
                .or(changed_index.as_mut())
                .unwrap_or(&mut target_index),
            scopes,
        );
        let target_entries: Vec<_> = target_index.iter().collect();
        for entry in target_entries {
            if skipped_unchanged.contains(&entry.path) {
                continue;
            }
            let path = materialization_path(&entry)?;
            if path.components().any(|component| {
                matches!(component, Component::Normal(name) if crate::workspace_paths::is_reserved_soda_component(&name.to_string_lossy()))
            }) {
                return Err(GitRepositoryError::Head(GitErrorDetails {
                    code: "ReservedSodaPath".to_owned(),
                    message: format!(
                        "refusing to check out reserved Soda metadata path '{}'",
                        path.display()
                    ),
                }));
            }
            if (!full_scope && !scope_matches_set(&path, &exact_scopes))
                || sparse.is_some_and(|selected| !selected.contains(&path))
            {
                continue;
            }
            let selected = match &selection {
                Ok(selected) => selected.contains(&path),
                // Replay selection and policy in the original order. A later
                // native tree error must not hide an earlier selected policy.
                Err(_) => {
                    let mut selected = git2::Index::new()
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    selected
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    materialization_selection(native, &mut selected, &path)?
                        == CheckoutSelection::Selected
                }
            };
            if !selected {
                continue;
            }
            if let Some(blocker) = materialization_blocker(root, &path, entry.mode)? {
                blockers.insert(blocker);
            }
            let conversion = if matches!(entry.mode, 0o100644 | 0o100755) {
                Some(attributes.checkout_conversion_cached(
                    &path,
                    attribute_flags,
                    &mut conversion_cache,
                )?)
            } else {
                None
            };
            leaves.push(CheckoutLeaf {
                entry,
                path,
                conversion,
            });
        }
        selection?;
        let leaf_ancestors = collect_path_ancestors(leaves.iter().map(|leaf| leaf.path.clone()));
        let mut deletions = BTreeSet::new();
        let mut baseline =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        match native.head().and_then(|head| head.peel_to_tree()) {
            Ok(head_tree) => baseline
                .read_tree(&head_tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?,
            Err(error) if error.code() == ErrorCode::UnbornBranch => {}
            Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
        }
        for entry in original.iter().chain(baseline.iter()) {
            let path = materialization_path(&entry)?;
            if (full_scope || scope_matches_set(&path, &exact_scopes))
                && target_index.get_path(&path, 0).is_none()
            {
                if entry.mode == 0o160000 && leaf_ancestors.contains(&path) {
                    blockers.insert(path.clone());
                }
                deletions.insert(path);
            }
        }
        if leaves.is_empty() && deletions.is_empty() && sparse.is_none() {
            return Ok(());
        }
        crate::perf::add("checkout:files", leaves.len());
        phases.next("checkout:read-files");
        let (writer, metadata) = {
            let open = || {
                open_native_repository(&self.info.git_dir)
                    .map_err(|error| GitRepositoryError::Discover(error_details(error)))
            };
            (open()?, open()?)
        };
        let mut writer_original = materialization_scratch(&original, None)?;
        writer
            .set_index(&mut writer_original)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let writer_odb = writer
            .odb()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let writer_memory = writer_odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        // Literal native scope excludes every path outside the removal target.
        fn empty_tree_on(repo: &Repository) -> Result<git2::Tree<'_>, GitRepositoryError> {
            let id = repo
                .treebuilder(None)
                .and_then(|builder| builder.write())
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            repo.find_tree(id)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        }
        let metadata_odb = metadata
            .odb()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let metadata_memory = metadata_odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut metadata_index = metadata
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        metadata_index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        leaves.sort_by_key(|leaf| match leaf.entry.mode {
            0o120000 => 1,
            0o160000 => 2,
            _ => 0,
        });
        struct PreparedCheckoutLeaf {
            entry: git2::IndexEntry,
            path: PathBuf,
            converted: Option<Vec<u8>>,
            nonregular: bool,
        }
        /* INVARIANT: Pre-stage every blob read and smudge/encoding conversion before mutating
        or deleting any live worktree path so filter failures leave the worktree intact. */
        let mut prepared_leaves = Vec::with_capacity(leaves.len());
        let mut filter_pool = crate::checkout_filter::FilterSessionPool::new();
        for leaf in leaves {
            let nonregular = leaf.conversion.is_none();
            let converted = if let Some(conversion) = leaf.conversion {
                let blob = native
                    .find_blob(leaf.entry.id)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                Some(conversion.apply_with_pool(
                    root,
                    &leaf.path,
                    leaf.entry.id,
                    blob.content(),
                    &mut filter_pool,
                )?)
            } else {
                None
            };
            prepared_leaves.push(PreparedCheckoutLeaf {
                entry: leaf.entry,
                path: leaf.path,
                converted,
                nonregular,
            });
        }
        filter_pool
            .finish()
            .map_err(GitRepositoryError::CheckoutForm)?;
        phases.next("checkout:write-files");
        if let Some(selected) = sparse {
            let empty_tree = empty_tree_on(&writer)?;
            for entry in original.iter() {
                let path = materialization_path(&entry)?;
                if !selected.contains(&path) && target_index.get_path(&path, 0).is_some() {
                    writer
                        .checkout_tree(
                            empty_tree.as_object(),
                            Some(&mut materialization_options(&path)),
                        )
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                }
            }
        }
        for path in &deletions {
            if leaf_ancestors.contains(path) {
                continue;
            }
            native
                .checkout_index(
                    Some(sparse_index.as_mut().unwrap_or(&mut target_index)),
                    Some(&mut materialization_options(path)),
                )
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        }
        if !blockers.is_empty() {
            let empty_tree = empty_tree_on(&writer)?;
            for path in &blockers {
                materialization_remove(&writer, &empty_tree, root, path)?;
            }
        }
        let publication_source = if full_scope { &target_index } else { &original };
        let mut publication = materialization_scratch(publication_source, None)?;
        for path in &deletions {
            if publication.get_path(path, 0).is_some() {
                publication
                    .remove_path(path)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }

        let mut regular_leaves = Vec::new();
        let mut nonregular_leaves = Vec::new();
        for leaf in prepared_leaves {
            if leaf.nonregular {
                nonregular_leaves.push(leaf);
            } else {
                regular_leaves.push(leaf);
            }
        }

        if !regular_leaves.is_empty() {
            let mut scratch = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let mut batch: Vec<(PathBuf, Oid, git2::IndexEntry)> = Vec::new();
            let mut batch_lower_paths: HashSet<String> = HashSet::new();

            let flush_regular_batch = |batch: &mut Vec<(PathBuf, Oid, git2::IndexEntry)>,
                                       scratch: &mut git2::Index,
                                       metadata_index: &mut git2::Index,
                                       publication: &mut git2::Index|
             -> Result<(), GitRepositoryError> {
                if batch.is_empty() {
                    return Ok(());
                }
                let remove_paths: Vec<&Path> = batch.iter().map(|(p, _, _)| p.as_path()).collect();
                let empty_tree = empty_tree_on(&writer)?;
                materialization_remove_batch(&writer, &empty_tree, root, &remove_paths)?;
                scratch
                    .clear()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                let mut options = CheckoutBuilder::new();
                // WHY: Removed directory and gitlink blockers must not be compared to HEAD.
                options
                    .force()
                    .baseline(&empty_tree)
                    .disable_filters(true)
                    .update_index(true)
                    .write_index(false)
                    .refresh(false)
                    .disable_pathspec_match(true);
                for (path, _, entry) in batch.iter() {
                    scratch
                        .add(entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    options.path(path);
                }
                // WHY: Target-backed capabilities preserve modes when core.filemode is false.
                metadata
                    .checkout_index(Some(scratch), Some(&mut options))
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                for (path, canonical, _) in batch.drain(..) {
                    let mut entry = metadata_index
                        .get_path(&path, 0)
                        .ok_or_else(|| index_input_error("native checkout metadata is missing"))?;
                    entry.id = canonical;
                    metadata_index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    publication
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                scratch
                    .clear()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                writer_memory
                    .reset()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                metadata_memory
                    .reset()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                Ok(())
            };

            for leaf in regular_leaves {
                let lower = leaf.path.to_string_lossy().to_ascii_lowercase();
                if !batch_lower_paths.insert(lower.clone()) {
                    flush_regular_batch(
                        &mut batch,
                        &mut scratch,
                        &mut metadata_index,
                        &mut publication,
                    )?;
                    batch_lower_paths.clear();
                    batch_lower_paths.insert(lower);
                }
                let mut entry = leaf.entry;
                let canonical = entry.id;
                if let Some(bytes) = leaf.converted {
                    entry.id = metadata_odb
                        .write(git2::ObjectType::Blob, &bytes)
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                }
                batch.push((leaf.path, canonical, entry));
            }
            flush_regular_batch(
                &mut batch,
                &mut scratch,
                &mut metadata_index,
                &mut publication,
            )?;
        }

        let mut writer_tree = None;
        for leaf in nonregular_leaves {
            let mut entry = leaf.entry;
            let canonical = entry.id;
            let resolved_tree = match writer_tree.as_ref() {
                Some(existing) => existing,
                None => {
                    let loaded = writer
                        .find_tree(tree.id())
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    writer_tree.insert(loaded)
                }
            };
            writer
                .checkout_tree(
                    resolved_tree.as_object(),
                    Some(&mut materialization_options(&leaf.path)),
                )
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            if entry.mode != 0o160000 {
                metadata_index
                    .add_path(&leaf.path)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                entry = metadata_index
                    .get_path(&leaf.path, 0)
                    .ok_or_else(|| index_input_error("native checkout metadata is missing"))?;
                entry.id = canonical;
                metadata_index
                    .add(&entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            writer_memory
                .reset()
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            metadata_memory
                .reset()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            publication
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        {
            let mut index = self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .clear()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in publication.iter() {
                index
                    .add(&entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))
        }
    }

    pub fn checkout_branch(&self, name: &str) -> Result<(), GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let target = reference.target().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "InvalidReferenceTarget".to_owned(),
                message: format!("local branch has no direct commit target: {reference_name}"),
            })
        })?;
        self.commit_start(target)?;
        self.checkout_clean_admission()?;
        self.materialize_checkout(target, Path::new(""), Some(target))?;
        self._repository
            .set_head(&reference_name)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub(crate) fn with_index_transaction<T, E>(
        &self,
        operation: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<GitRepositoryError> + fmt::Display,
    {
        let mut original = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let index_path = self._repository.path().join("index");
        // Nested checkouts use the reserved private index, not another index.lock.
        if original.path() != Some(index_path.as_path()) {
            return operation();
        }
        #[cfg(test)]
        run_test_before_index_lock_hook();
        let result = write_index_transaction(self._repository.path(), |temporary_index, _| {
            let mut private = git2::Index::open(temporary_index)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            self._repository
                .set_index(&mut private)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let edited = operation();
            let restored = self
                ._repository
                .set_index(&mut original)
                .map_err(|error| GitRepositoryError::Index(error_details(error)));
            match (edited, restored) {
                (Err(error), Err(restore)) => Err(index_input_error(&format!(
                    "{error}; restoring the repository index handle failed: {restore}"
                ))
                .into()),
                (Err(error), Ok(())) => Err(error),
                (Ok(_), Err(error)) => Err(error.into()),
                (Ok(value), Ok(())) => Ok(value),
            }
        });
        if result.is_ok() {
            original
                .read(true)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        result
    }

    pub(crate) fn checkout_reference_cas(
        &self,
        reference_name: &str,
        expected: Oid,
        target: Oid,
        attached: bool,
    ) -> Result<(), GitRepositoryError> {
        self.checkout_reference_at(
            reference_name,
            Some(expected),
            expected,
            target,
            attached,
            None,
        )
    }

    pub(crate) fn checkout_sidequest_cas(
        &self,
        origin_ref: &str,
        expected: Oid,
        stream_ref: &str,
        stream_tip: Oid,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        self.checkout_reference_at(
            origin_ref,
            Some(expected),
            expected,
            target,
            origin_ref.starts_with("refs/heads/"),
            Some((stream_ref, stream_tip)),
        )
    }

    pub(crate) fn checkout_reference_at(
        &self,
        reference_name: &str,
        expected: Option<Oid>,
        expected_head: Oid,
        target: Oid,
        attached: bool,
        source_ref: Option<(&str, Oid)>,
    ) -> Result<(), GitRepositoryError> {
        // Lock references before index.lock (RepoRef < GitIndex) so refs never
        // advance before index publication succeeds.
        let mut transaction = OwnedReferenceTransaction::new(self)?;
        transaction.lock_ref("HEAD", GitRepositoryError::Head)?;
        transaction.lock_ref(reference_name, GitRepositoryError::Reference)?;
        if let Some((source, source_tip)) = source_ref {
            transaction.lock_ref(source, GitRepositoryError::Reference)?;
            let head = self
                ._repository
                .find_reference("HEAD")
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            if self.resolve_reference_oid(source)? != source_tip
                || head
                    .symbolic_target()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?
                    != attached.then_some(reference_name)
            {
                return Err(index_input_error(
                    "sidequest or origin checkout changed before finish",
                ));
            }
        }
        let actual = match self._repository.find_reference(reference_name) {
            Ok(reference) => Some(reference.target().ok_or_else(|| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "InvalidReferenceTarget".to_owned(),
                    message: format!("{reference_name} must point directly to a commit"),
                })
            })?),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if actual != expected || self.head_commit()? != expected_head {
            return Err(GitRepositoryError::Head(GitErrorDetails {
                code: "HeadTipMismatch".to_owned(),
                message: format!("HEAD or {reference_name} changed before checkout"),
            }));
        }

        if source_ref.is_some() && target == expected_head {
            return self.ensure_clean_worktree_for_checkout(target);
        }
        let mut materialized_worktree = false;
        let index_publish = self.with_index_transaction(|| {
            // WHY: Validates clean-filter admission and dirty worktree state in one pass.
            self.ensure_clean_worktree_for_checkout(target)?;
            self.materialize_checkout_locked(target, Path::new(""), Some(target), None, true)?;
            materialized_worktree = true;
            Ok::<(), GitRepositoryError>(())
        });
        if let Err(error) = index_publish {
            drop(transaction);
            if materialized_worktree {
                // WHY: Refs and .git/index stayed at expected_head while the worktree moved to target.
                if let Err(rollback) =
                    self.materialize_checkout(expected_head, Path::new(""), Some(expected_head))
                {
                    return Err(GitRepositoryError::Head(GitErrorDetails {
                        code: "CheckoutRollbackFailed".to_owned(),
                        message: format!(
                            "{error}; worktree rollback to {expected_head} failed: {rollback}"
                        ),
                    }));
                }
            }
            return Err(error);
        }

        transaction.set_target(
            reference_name,
            target,
            None,
            "checkout",
            GitRepositoryError::Reference,
        )?;
        if attached {
            transaction.set_symbolic_target(
                "HEAD",
                reference_name,
                None,
                "checkout",
                GitRepositoryError::Head,
            )
        } else {
            transaction.set_target("HEAD", target, None, "checkout", GitRepositoryError::Head)
        }?;

        #[cfg(test)]
        let ref_commit = if take_test_fail_ref_commit() {
            drop(transaction);
            Err(GitRepositoryError::Reference(GitErrorDetails {
                code: "InjectedRefCommitFailure".to_owned(),
                message: "injected ref commit failure".to_owned(),
            }))
        } else {
            transaction.commit(GitRepositoryError::Reference)
        };
        #[cfg(not(test))]
        let ref_commit = transaction.commit(GitRepositoryError::Reference);

        if let Err(error) = ref_commit {
            if let Err(rollback) =
                self.materialize_checkout(expected_head, Path::new(""), Some(expected_head))
            {
                return Err(GitRepositoryError::Head(GitErrorDetails {
                    code: "CheckoutRollbackFailed".to_owned(),
                    message: format!(
                        "{error}; checkout rollback to {expected_head} failed: {rollback}"
                    ),
                }));
            }
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn unstage_index_paths(
        &self,
        paths: &[String],
    ) -> Result<PathBuf, GitRepositoryError> {
        let _sample = crate::perf::sample("git:unstage-index");
        for path in paths {
            validate_repository_relative_path(Path::new(path))?;
        }
        let git_dir = self._repository.path();
        let backup_path = git_dir.join(format!("index.doctor-{}.backup", uuid::Uuid::new_v4()));
        let publish = write_index_transaction(git_dir, |temporary_index, bytes| {
            write_index_backup(&backup_path, bytes)?;
            let mut baseline = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            if let Some(head) = self.info().head.as_deref() {
                let target = Oid::from_str(head)
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                let tree = self
                    .commit_start(target)?
                    .tree()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                baseline
                    .read_tree(&tree)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            let mut index = git2::Index::open(temporary_index)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for path in paths {
                let path = Path::new(path);
                for stage in 0..=3 {
                    if index.get_path(path, stage).is_some() {
                        index
                            .remove(path, stage)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                }
                if let Some(entry) = baseline.get_path(path, 0) {
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let current = Self::discover(git_dir)?;
            if current.info().head != self.info().head {
                return Err(index_input_error("HEAD changed during index unstaging"));
            }
            Ok(())
        });
        if let Err(error) = publish {
            return Err(GitRepositoryError::Index(GitErrorDetails {
                code: "IndexUnstage".to_owned(),
                message: format!("{error}; original index backup: {}", backup_path.display()),
            }));
        }
        // WHY: Force-refresh this handle's cached index so immediate staged checks see the published index.
        if let Ok(mut index) = self._repository.index() {
            let _ = index.read(true);
        }
        Ok(backup_path)
    }

    pub(crate) fn refresh_phantom_path(
        &self,
        target: Oid,
        path: &Path,
    ) -> Result<(), GitRepositoryError> {
        validate_repository_relative_path(path)?;
        write_index_transaction(self._repository.path(), |temporary_index, _bytes| {
            self.refresh_locked_phantom_index(target, path, temporary_index)
        })?;
        let persisted = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if persisted
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?
            .id()
            != target
        {
            return Err(index_input_error("HEAD changed during phantom repair"));
        }
        if persisted
            .status_file(path)
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?
            != LibgitStatus::CURRENT
        {
            return Err(index_input_error(
                "phantom path remains modified after stat refresh",
            ));
        }
        Ok(())
    }

    pub(super) fn refresh_locked_phantom_index(
        &self,
        target: Oid,
        path: &Path,
        lock_path: &Path,
    ) -> Result<(), GitRepositoryError> {
        // Keep a rejected refresh out of the caller's shared in-memory index.
        let repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let head = repository
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        if head.id() != target {
            return Err(index_input_error("HEAD changed before phantom repair"));
        }
        let tree = head
            .tree()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let tree_entry = tree
            .get_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = git2::Index::open(lock_path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        repository
            .set_index(&mut index)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let original = index
            .get_path(path, 0)
            .ok_or_else(|| index_input_error("phantom path has no stage-zero index entry"))?;
        if (1..=3).any(|stage| index.get_path(path, stage).is_some())
            || original.id != tree_entry.id()
            || original.mode != tree_entry.filemode() as u32
        {
            return Err(index_input_error("phantom path index differs from HEAD"));
        }
        index
            .add_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut refreshed = index
            .get_path(path, 0)
            .ok_or_else(|| index_input_error("phantom refresh produced no index entry"))?;
        if refreshed.id != original.id
            || refreshed.mode != original.mode
            || refreshed.path != original.path
        {
            return Err(index_input_error(
                "phantom path changed during stat refresh",
            ));
        }
        refreshed.flags = original.flags;
        refreshed.flags_extended = original.flags_extended;
        index
            .add(&refreshed)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub fn restore_head(
        &self,
        head: &str,
        ref_name: Option<&str>,
    ) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:restore-head");
        let oid = Oid::from_str(head).map_err(|error| {
            GitRepositoryError::Head(GitErrorDetails {
                code: "InvalidObjectId".to_owned(),
                message: error.message().to_owned(),
            })
        })?;
        let commit = self
            ._repository
            .find_commit(oid)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;

        if let Some(name) = ref_name
            .filter(|name| name.starts_with("refs/heads/") && name.len() > "refs/heads/".len())
        {
            git2::Reference::normalize_name(name, git2::ReferenceFormat::NORMAL)
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        }
        self.materialize_checkout(oid, Path::new(""), Some(oid))?;

        match ref_name {
            Some(name) if name.starts_with("refs/heads/") && name.len() > "refs/heads/".len() => {
                self._repository
                    .reference(name, oid, true, "restore snapshot HEAD")
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                self._repository
                    .set_head(name)
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            }
            _ => self
                ._repository
                .set_head_detached(oid)
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?,
        }

        self._repository
            .reset(commit.as_object(), ResetType::Mixed, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    /// Returns to a branch that has no commit yet. Worktree files stay, because an unborn branch
    /// tracks nothing and Git holds no older content for them.
    pub(crate) fn restore_unborn_head(&self, ref_name: &str) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:restore-head");
        let head_error = |error| GitRepositoryError::Head(error_details(error));
        self._repository.set_head(ref_name).map_err(head_error)?;
        match self._repository.find_reference(ref_name) {
            Ok(mut branch) => branch.delete().map_err(head_error)?,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(head_error(error)),
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .clear()
            .and_then(|()| index.write())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub fn validate_stream_refs(
        &self,
        streams: &BTreeMap<String, String>,
    ) -> Result<(), GitRepositoryError> {
        for (name, tip) in streams {
            stream_reference_name(name)?;
            let oid = Oid::from_str(tip).map_err(|error| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "InvalidObjectId".to_owned(),
                    message: error.message().to_owned(),
                })
            })?;
            self._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }
        Ok(())
    }

    pub fn restore_stream_refs(
        &self,
        current: &BTreeMap<String, String>,
        restored: &BTreeMap<String, String>,
    ) -> Result<usize, GitRepositoryError> {
        let _sample = crate::perf::sample("git:update-ref");
        self.validate_stream_refs(restored)?;
        let mut changed = 0;

        for name in current.keys() {
            if restored.contains_key(name) {
                continue;
            }
            let reference_name = stream_reference_name(name)?;
            match self._repository.find_reference(&reference_name) {
                Ok(mut reference) => {
                    reference
                        .delete()
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    changed += 1;
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            }
        }

        for (name, tip) in restored {
            let oid = Oid::from_str(tip).map_err(|error| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "InvalidObjectId".to_owned(),
                    message: error.message().to_owned(),
                })
            })?;
            let reference_name = stream_reference_name(name)?;
            self._repository
                .reference(&reference_name, oid, true, "restore snapshot stream ref")
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            changed += 1;
        }

        Ok(changed)
    }
}
