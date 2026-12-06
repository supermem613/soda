use super::checkout::{
    collect_path_ancestors, materialization_remove_batch, CheckoutConversionCache,
};
use super::*;
use std::collections::{HashMap, HashSet};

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

fn is_direct_checkout_path(path: &Path) -> bool {
    if validate_repository_relative_path(path).is_err() {
        return false;
    }
    for component in path.components() {
        let Component::Normal(segment) = component else {
            return false;
        };
        let Some(name) = segment.to_str() else {
            return false;
        };
        if name.is_empty() || !name.is_ascii() || name.eq_ignore_ascii_case(".git") {
            return false;
        }
        if name.ends_with('.') || name.ends_with(' ') {
            return false;
        }
        if name.bytes().any(|byte| {
            byte < 0x20 || matches!(byte, b'<' | b'>' | b':' | b'"' | b'|' | b'?' | b'*' | b'~')
        }) {
            return false;
        }
        let stem = name.split('.').next().unwrap_or(name);
        if is_windows_reserved_device_name(stem) {
            return false;
        }
    }
    true
}

fn is_windows_reserved_device_name(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(unix)]
fn existing_file_mode_matches(meta: &std::fs::Metadata, mode: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let existing_exec = (meta.mode() & 0o111) != 0;
    let target_exec = mode == 0o100755;
    existing_exec == target_exec
}

#[cfg(not(unix))]
fn existing_file_mode_matches(_meta: &std::fs::Metadata, _mode: u32) -> bool {
    true
}

fn is_direct_regular_target(
    root: &Path,
    path: &Path,
    mode: u32,
) -> Result<bool, GitRepositoryError> {
    if !is_direct_checkout_path(path) || !matches!(mode, 0o100644 | 0o100755) {
        return Ok(false);
    }
    if materialization_blocker(root, path, mode)?.is_some() {
        return Ok(false);
    }
    match std::fs::symlink_metadata(root.join(path)) {
        Ok(meta) => Ok(!meta.file_type().is_symlink()
            && meta.is_file()
            && existing_file_mode_matches(&meta, mode)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(!cfg!(unix) || mode == 0o100644)
        }
        Err(_) => Ok(false),
    }
}

fn try_direct_write_prepared(
    root: &Path,
    prepared: &[(PathBuf, git2::IndexEntry, Vec<u8>)],
) -> Option<Vec<git2::IndexEntry>> {
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    let mut updated = Vec::with_capacity(prepared.len());
    for (path, entry, converted) in prepared {
        let abs_path = root.join(path);
        if let Some(parent) = abs_path.parent() {
            if !created_dirs.contains(parent) {
                if std::fs::create_dir_all(parent).is_err() {
                    return None;
                }
                created_dirs.insert(parent.to_path_buf());
            }
        }
        if std::fs::write(&abs_path, converted).is_err() {
            return None;
        }
        let meta = std::fs::symlink_metadata(&abs_path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        let mut updated_entry = git2::IndexEntry {
            ctime: entry.ctime,
            mtime: entry.mtime,
            dev: entry.dev,
            ino: entry.ino,
            mode: entry.mode,
            uid: entry.uid,
            gid: entry.gid,
            file_size: entry.file_size,
            id: entry.id,
            flags: entry.flags,
            flags_extended: entry.flags_extended,
            path: entry.path.clone(),
        };
        super::index_and_commit::populate_index_entry_stat(&mut updated_entry, &meta);
        updated.push(updated_entry);
    }
    Some(updated)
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
        target: Oid,
        tree: &git2::Tree<'_>,
        attribute_commit: Option<Oid>,
    ) -> Result<bool, GitRepositoryError> {
        let native = &self._repository;
        let Ok(head) = native.head() else {
            return Ok(false);
        };
        /* WHY: If HEAD already points to `target` (for example after an attached branch ref
        advanced before checkout), `head_tree` no longer describes the pre-checkout index. */
        if head.target() == Some(target) {
            return Ok(false);
        }
        let Ok(head_tree) = head.peel_to_tree() else {
            return Ok(false);
        };
        if head_tree.get_name(".sd").is_some() {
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
            if entry.path == b".sd"
                || entry.path.starts_with(b".sd/")
                || entry.path.starts_with(b".sd\\")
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

        let mut all_direct_regular = true;
        for (path, entry) in &changed_entries {
            if !is_direct_regular_target(root, path, entry.mode)? {
                all_direct_regular = false;
                break;
            }
        }

        let selection = if all_direct_regular {
            None
        } else {
            let mut changed_index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for (_, entry) in &changed_entries {
                changed_index
                    .add(entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            let scope = Path::new("");
            Some(materialization_batch_selection(
                native,
                &mut changed_index,
                scope,
            ))
        };

        let needs_attr_repo = attribute_commit.is_some() && !gitattr_entries.is_empty();
        let mut metadata_repo = if needs_attr_repo {
            Some(Self::open(&self.info.git_dir)?)
        } else {
            None
        };
        if needs_attr_repo {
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
        let attributes = if needs_attr_repo {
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
                None => true,
                Some(Ok(selected)) => selected.contains(&path),
                Some(Err(_)) => {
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
            if !all_direct_regular {
                if let Some(blocker) = materialization_blocker(root, &path, entry.mode)? {
                    blockers.insert(blocker);
                }
            }
            let conversion = attributes.checkout_conversion_cached(
                &path,
                attribute_flags,
                &mut conversion_cache,
            )?;
            leaves.push((path, entry, conversion));
        }
        if let Some(selection) = selection {
            selection?;
        }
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
        let direct_written = if all_direct_regular && blockers.is_empty() && !prepared.is_empty() {
            try_direct_write_prepared(root, &prepared)
        } else {
            None
        };
        if let Some(entries) = direct_written {
            updated_entries = entries;
        } else if !blockers.is_empty() || !prepared.is_empty() {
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

    /// Fast path for `checkout_paths_at` that updates only the requested regular/deleted paths
    /// in worktree and `.git/index` without reading or scanning the full target tree.
    /// Returns `Ok(true)` when handled, or `Ok(false)` to fall back to per-path checkout.
    pub(super) fn try_materialize_scoped_paths_locked(
        &self,
        root: &Path,
        original: &git2::Index,
        tree: &git2::Tree<'_>,
        paths: &[&Path],
    ) -> Result<bool, GitRepositoryError> {
        if paths.is_empty() || paths.len() > CLEAN_DIFF_FAST_PATH_MAX_PATHS {
            return Ok(false);
        }
        let native = &self._repository;

        let mut changed_entries: Vec<(PathBuf, git2::IndexEntry)> = Vec::new();
        let mut deletions: BTreeSet<PathBuf> = BTreeSet::new();
        let mut touched_folded: HashMap<String, Vec<u8>> = HashMap::new();
        let mut touched_exact: HashSet<Vec<u8>> = HashSet::new();
        let mut touched_ascii_paths: Vec<Vec<u8>> = Vec::new();
        let mut has_non_ascii_touched = false;

        for &path in paths {
            if path_has_reserved_soda_component(path) {
                return Ok(false);
            }
            let Some(path_str) = path.to_str() else {
                return Ok(false);
            };
            let normalized = path_str.replace('\\', "/");
            let path_bytes = normalized.as_bytes();
            if is_gitattributes_path(path_bytes) {
                return Ok(false);
            }
            let path_buf = PathBuf::from(&normalized);
            let folded = fold_path_for_collision(&normalized);
            if let Some(existing) = touched_folded.insert(folded, path_bytes.to_vec()) {
                if existing != path_bytes {
                    return Ok(false);
                }
            }
            if !touched_exact.insert(path_bytes.to_vec()) {
                continue;
            }
            if normalized.is_ascii() {
                touched_ascii_paths.push(path_bytes.to_vec());
            } else {
                has_non_ascii_touched = true;
            }

            match tree.get_path(Path::new(&normalized)) {
                Ok(entry) => {
                    let mode = u32::try_from(entry.filemode()).unwrap_or(0);
                    if !matches!(mode, 0o100644 | 0o100755)
                        || entry.kind() != Some(git2::ObjectType::Blob)
                    {
                        return Ok(false);
                    }
                    if !is_direct_regular_target(root, &path_buf, mode)? {
                        return Ok(false);
                    }
                    let index_entry = git2::IndexEntry {
                        ctime: git2::IndexTime::new(0, 0),
                        mtime: git2::IndexTime::new(0, 0),
                        dev: 0,
                        ino: 0,
                        mode,
                        uid: 0,
                        gid: 0,
                        file_size: 0,
                        id: entry.id(),
                        flags: 0,
                        flags_extended: 0,
                        path: path_bytes.to_vec(),
                    };
                    changed_entries.push((path_buf, index_entry));
                }
                Err(error) if error.code() == ErrorCode::NotFound => {
                    deletions.insert(path_buf);
                }
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            }
        }

        /* WHY: Reject case collisions, directory/file prefix overlaps, and conflicted or
        SKIP_WORKTREE index entries on any touched path before mutating the worktree. */
        for entry in original.iter() {
            if touched_exact.contains(&entry.path) {
                if entry.flags & (0x3000 | git2::IndexEntryFlag::VALID.bits()) != 0
                    || entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()
                        != 0
                {
                    return Ok(false);
                }
                continue;
            }
            if entry.path.is_ascii() {
                for touched in &touched_ascii_paths {
                    if entry.path.len() == touched.len() && entry.path.eq_ignore_ascii_case(touched)
                    {
                        return Ok(false);
                    }
                    if (entry.path.len() > touched.len()
                        && entry.path[touched.len()] == b'/'
                        && entry.path[..touched.len()].eq_ignore_ascii_case(touched))
                        || (touched.len() > entry.path.len()
                            && touched[entry.path.len()] == b'/'
                            && touched[..entry.path.len()].eq_ignore_ascii_case(&entry.path))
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
        }

        let mut conversion_cache = CheckoutConversionCache::load(self)?;
        let mut prepared = Vec::with_capacity(changed_entries.len());
        let mut filter_pool = crate::checkout_filter::FilterSessionPool::new();
        for (path, entry) in changed_entries {
            let conversion = self.checkout_conversion_cached(
                &path,
                AttrCheckFlags::default(),
                &mut conversion_cache,
            )?;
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

        let updated_entries = if prepared.is_empty() {
            Vec::new()
        } else {
            let Some(entries) = try_direct_write_prepared(root, &prepared) else {
                return Ok(false);
            };
            entries
        };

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
