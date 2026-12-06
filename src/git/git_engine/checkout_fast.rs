use super::checkout::{
    collect_path_ancestors, materialization_remove_batch, CheckoutConversionCache,
};
use super::*;
use std::collections::HashMap;

/// Upper bound on diff size for the clean-diff checkout fast path.
/// Above 256 changed paths, the general path's bulk index scans are comparable.
const CLEAN_DIFF_FAST_PATH_MAX_PATHS: usize = 256;

fn is_gitattributes_path(path: &[u8]) -> bool {
    path == b".gitattributes" || path.ends_with(b"/.gitattributes")
}

fn empty_tree_on(repo: &Repository) -> Result<git2::Tree<'_>, GitRepositoryError> {
    let id = repo
        .treebuilder(None)
        .and_then(|builder| builder.write())
        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
    repo.find_tree(id)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))
}

fn diff_file_index_entry(
    file: &git2::DiffFile<'_>,
) -> Result<Option<(PathBuf, git2::IndexEntry)>, GitRepositoryError> {
    let mode = u32::from(file.mode());
    if !matches!(mode, 0o100644 | 0o100755) {
        return Ok(None);
    }
    let Some(path_bytes) = file.path_bytes() else {
        return Ok(None);
    };
    let Ok(path_str) = std::str::from_utf8(path_bytes) else {
        return Ok(None);
    };
    let path = PathBuf::from(path_str);
    let entry = git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: file.id(),
        flags: 0,
        flags_extended: 0,
        path: path_bytes.to_vec(),
    };
    Ok(Some((path, entry)))
}

fn fold_path_for_collision(path: &str) -> String {
    if path.is_ascii() {
        path.to_ascii_lowercase()
    } else {
        path.to_lowercase()
    }
}

fn path_has_reserved_soda_component(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(
            component,
            Component::Normal(name)
                if crate::workspace_paths::is_reserved_soda_component(&name.to_string_lossy())
        )
    })
}

impl GitRepository {
    /// Fast path for `materialize_checkout_locked` when the worktree was verified clean
    /// under `index.lock` with full-tree scope (`sparse.is_none() && scope.is_empty()`).
    /// Uses `diff_tree_to_tree(HEAD, target)` so only changed/deleted paths are processed
    /// and unchanged entries retain their live stat cache in `.git/index`.
    /// Returns `Ok(true)` when handled, or `Ok(false)` to fall back to the general path.
    pub(super) fn try_materialize_clean_diff_locked(
        &self,
        root: &Path,
        original: &git2::Index,
        tree: &git2::Tree<'_>,
        attribute_commit: Option<Oid>,
    ) -> Result<bool, GitRepositoryError> {
        let native = &self._repository;
        let Ok(head_tree) = native.head().and_then(|head| head.peel_to_tree()) else {
            return Ok(false);
        };
        let mut head_index_opts = DiffOptions::new();
        head_index_opts
            .include_ignored(false)
            .include_untracked(false);
        let head_vs_index = native
            .diff_tree_to_index(Some(&head_tree), Some(original), Some(&mut head_index_opts))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if head_vs_index.deltas().len() != 0 {
            return Ok(false);
        }

        let diff = native
            .diff_tree_to_tree(Some(&head_tree), Some(tree), None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if diff.deltas().len() > CLEAN_DIFF_FAST_PATH_MAX_PATHS {
            return Ok(false);
        }

        let mut changed_entries: Vec<(PathBuf, git2::IndexEntry)> = Vec::new();
        let mut deletions: BTreeSet<PathBuf> = BTreeSet::new();
        let mut touched_folded: HashMap<String, Vec<u8>> = HashMap::new();
        let mut touched_ascii_paths: Vec<Vec<u8>> = Vec::new();
        let mut has_non_ascii_touched = false;

        for delta in diff.deltas() {
            match delta.status() {
                git2::Delta::Added | git2::Delta::Modified | git2::Delta::Typechange => {
                    let old_file = delta.old_file();
                    if delta.status() != git2::Delta::Added
                        && !matches!(u32::from(old_file.mode()), 0o100644 | 0o100755)
                    {
                        return Ok(false);
                    }
                    let new_file = delta.new_file();
                    if new_file.path_bytes().is_some_and(is_gitattributes_path) {
                        return Ok(false);
                    }
                    let Some((path, entry)) = diff_file_index_entry(&new_file)? else {
                        return Ok(false);
                    };
                    if path_has_reserved_soda_component(&path) {
                        return Err(GitRepositoryError::Head(GitErrorDetails {
                            code: "ReservedSodaPath".to_owned(),
                            message: format!(
                                "refusing to check out reserved Soda metadata path '{}'",
                                path.display()
                            ),
                        }));
                    }
                    let path_str = std::str::from_utf8(&entry.path).unwrap_or_default();
                    let folded = fold_path_for_collision(path_str);
                    if let Some(existing) = touched_folded.insert(folded, entry.path.clone()) {
                        if existing != entry.path {
                            return Ok(false);
                        }
                    }
                    if path_str.is_ascii() {
                        touched_ascii_paths.push(entry.path.clone());
                    } else {
                        has_non_ascii_touched = true;
                    }
                    changed_entries.push((path, entry));
                }
                git2::Delta::Deleted => {
                    let old_file = delta.old_file();
                    if !matches!(u32::from(old_file.mode()), 0o100644 | 0o100755) {
                        return Ok(false);
                    }
                    let Some(path_bytes) = old_file.path_bytes() else {
                        return Ok(false);
                    };
                    if is_gitattributes_path(path_bytes) {
                        return Ok(false);
                    }
                    let Ok(path_str) = std::str::from_utf8(path_bytes) else {
                        return Ok(false);
                    };
                    let folded = fold_path_for_collision(path_str);
                    if let Some(existing) = touched_folded.insert(folded, path_bytes.to_vec()) {
                        if existing != path_bytes {
                            return Ok(false);
                        }
                    }
                    if path_str.is_ascii() {
                        touched_ascii_paths.push(path_bytes.to_vec());
                    } else {
                        has_non_ascii_touched = true;
                    }
                    deletions.insert(PathBuf::from(path_str));
                }
                _ => return Ok(false),
            }
        }

        if changed_entries.is_empty() && deletions.is_empty() {
            return Ok(true);
        }

        let mut gitattr_entries: Vec<git2::IndexEntry> = Vec::new();
        for entry in original.iter() {
            if entry.flags & (0x3000 | git2::IndexEntryFlag::VALID.bits()) != 0
                || entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
            {
                return Ok(false);
            }
            if entry.path.is_ascii() {
                for touched in &touched_ascii_paths {
                    if entry.path.len() == touched.len()
                        && entry.path.eq_ignore_ascii_case(touched)
                        && entry.path != *touched
                    {
                        return Ok(false);
                    }
                }
            } else if has_non_ascii_touched {
                if let Ok(path_str) = std::str::from_utf8(&entry.path) {
                    let folded = path_str.to_lowercase();
                    if let Some(touched) = touched_folded.get(&folded) {
                        if *touched != entry.path {
                            return Ok(false);
                        }
                    }
                }
            }
            if is_gitattributes_path(&entry.path) {
                gitattr_entries.push(entry);
            }
        }

        let mut changed_index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for (_, entry) in &changed_entries {
            changed_index
                .add(entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }

        let scope = Path::new("");
        let selection = materialization_batch_selection(native, &mut changed_index, scope);

        let mut metadata_repo = if attribute_commit.is_some() || !changed_entries.is_empty() {
            Some(Self::open(&self.info.git_dir)?)
        } else {
            None
        };
        if attribute_commit.is_some() {
            if let Some(repo) = metadata_repo.as_ref() {
                let mut attr_index = git2::Index::new()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                for entry in &gitattr_entries {
                    attr_index
                        .add(entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                repo._repository
                    .set_index(&mut attr_index)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            }
        }
        let attributes = if attribute_commit.is_some() {
            metadata_repo.as_ref().unwrap_or(self)
        } else {
            self
        };
        let attribute_flags = if attribute_commit.is_some() {
            AttrCheckFlags::INDEX_ONLY
        } else {
            AttrCheckFlags::default()
        };
        let mut conversion_cache = CheckoutConversionCache::load(attributes)?;

        let changed_count = changed_entries.len();
        let mut leaves = Vec::with_capacity(changed_count);
        let mut blockers = BTreeSet::new();
        for (path, entry) in changed_entries {
            let selected = match &selection {
                Ok(selected) => selected.contains(&path),
                Err(_) => {
                    let mut single = git2::Index::new()
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    single
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    materialization_selection(native, &mut single, &path)?
                        == CheckoutSelection::Selected
                }
            };
            if !selected {
                continue;
            }
            if let Some(blocker) = materialization_blocker(root, &path, entry.mode)? {
                blockers.insert(blocker);
            }
            let conversion = attributes.checkout_conversion_cached(
                &path,
                attribute_flags,
                &mut conversion_cache,
            )?;
            leaves.push((path, entry, conversion));
        }
        selection?;
        // WHY: If any changed entry was not selected by libgit2 dry-run, fall back so
        // full target_index publication handles its index entry identically.
        if leaves.len() != changed_count {
            return Ok(false);
        }

        if leaves.is_empty() && deletions.is_empty() {
            return Ok(true);
        }

        // INVARIANT: Pre-stage every blob read and smudge/encoding conversion before mutating
        // or deleting any live worktree path so filter failures leave the worktree intact.
        let mut prepared = Vec::with_capacity(leaves.len());
        let mut filter_pool = crate::checkout_filter::FilterSessionPool::new();
        for (path, entry, conversion) in leaves {
            let blob = native
                .find_blob(entry.id)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let converted = conversion.apply_with_pool(
                root,
                &path,
                entry.id,
                blob.content(),
                &mut filter_pool,
            )?;
            prepared.push((path, entry, converted));
        }
        filter_pool
            .finish()
            .map_err(GitRepositoryError::CheckoutForm)?;

        let leaf_ancestors =
            collect_path_ancestors(prepared.iter().map(|(path, _, _)| path.clone()));
        if !deletions.is_empty() {
            let mut empty_index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for path in &deletions {
                if leaf_ancestors.contains(path) {
                    continue;
                }
                native
                    .checkout_index(
                        Some(&mut empty_index),
                        Some(&mut materialization_options(path)),
                    )
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            }
        }

        let mut updated_entries: Vec<git2::IndexEntry> = Vec::with_capacity(prepared.len());
        if !blockers.is_empty() || !prepared.is_empty() {
            let repo = match metadata_repo.take() {
                Some(repo) => repo,
                None => Self::open(&self.info.git_dir)?,
            };
            let metadata = &repo._repository;
            let metadata_odb = metadata
                .odb()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let metadata_memory = metadata_odb
                .add_new_mempack_backend(3)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

            if !blockers.is_empty() {
                let empty_tree = empty_tree_on(metadata)?;
                for path in &blockers {
                    materialization_remove(metadata, &empty_tree, root, path)?;
                }
            }

            if !prepared.is_empty() {
                let mut metadata_index = git2::Index::new()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                for (_, entry, _) in &prepared {
                    metadata_index
                        .add(entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                metadata
                    .set_index(&mut metadata_index)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

                let mut scratch = git2::Index::new()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                let mut batch: Vec<(PathBuf, Oid, git2::IndexEntry)> =
                    Vec::with_capacity(prepared.len());
                for (path, mut entry, converted) in prepared {
                    let canonical = entry.id;
                    entry.id = metadata_odb
                        .write(git2::ObjectType::Blob, &converted)
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                    batch.push((path, canonical, entry));
                }

                let remove_paths: Vec<&Path> =
                    batch.iter().map(|(path, _, _)| path.as_path()).collect();
                let empty_tree = empty_tree_on(metadata)?;
                materialization_remove_batch(metadata, &empty_tree, root, &remove_paths)?;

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
                for (path, _, entry) in &batch {
                    scratch
                        .add(entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    options.path(path);
                }
                // WHY: Target-backed entries in metadata_index preserve modes when core.filemode is false.
                metadata
                    .checkout_index(Some(&mut scratch), Some(&mut options))
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                for (path, canonical, _) in batch {
                    let mut entry = metadata_index
                        .get_path(&path, 0)
                        .ok_or_else(|| index_input_error("native checkout metadata is missing"))?;
                    entry.id = canonical;
                    updated_entries.push(entry);
                }
                metadata_memory
                    .reset()
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }

        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for path in &deletions {
            if index.get_path(path, 0).is_some() {
                index
                    .remove_path(path)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }
        for entry in &updated_entries {
            index
                .add(entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(true)
    }
}
