use super::*;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::io::Read;
use std::time::UNIX_EPOCH;

/// Below 256 tracked entries or 64 stat-mismatched entries, single-threaded
/// libgit2 status finishes in tens of milliseconds without thread/index setup.
const FAST_CLEAN_INDEX_MIN_ENTRIES: usize = 256;
const FAST_CLEAN_INDEX_MIN_MISMATCHED: usize = 64;
/// Strided probe size used to skip the full multi-threaded stat scan when an
/// index stat cache is fresh. Measured on 3,000-file repos: 64 probes take
/// under 1 ms vs ~25 ms for a full 8-thread stat walk that returns None.
const FAST_CLEAN_INDEX_PROBE_SAMPLES: usize = 64;
const FAST_CLEAN_INDEX_PROBE_MIN_HITS: usize = 2;
/// Measured on sunshine (15,493 entries, 66.3 MB hashed): 8 threads finished in
/// 637 ms while 16 threads hit filesystem contention on Windows.
const FAST_CLEAN_INDEX_MAX_THREADS: usize = 8;
const FAST_CLEAN_HASH_BUF_BYTES: usize = 64 * 1024;

fn is_fast_clean_candidate_mismatched(
    entry: &git2::IndexEntry,
    worktree: &Path,
    filemode_enabled: bool,
) -> Option<u64> {
    if !matches!(entry.mode, 0o100644 | 0o100755)
        || (entry.flags & 0x3000) != 0
        || (entry.flags & git2::IndexEntryFlag::VALID.bits()) != 0
        || (entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()) != 0
    {
        return None;
    }
    let rel = std::str::from_utf8(&entry.path).ok()?;
    let meta = std::fs::symlink_metadata(worktree.join(rel)).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    if filemode_enabled {
        #[cfg(unix)]
        let is_exec = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let is_exec = false;
        if is_exec != (entry.mode == 0o100755) {
            return None;
        }
    }
    let disk_len = meta.len();
    if index_stat_matches_metadata(entry, &meta, disk_len) {
        return None;
    }
    Some(disk_len)
}

/// Index stat data for files that a restore writes. Line-ending conversion lets a file that equals
/// its blob have another size, and Git then reports it as modified. A file with the same size and
/// a new time is read again by every status.
pub(crate) struct RewrittenIndexStats<'a> {
    repo: &'a GitRepository,
    index: git2::Index,
    clean: trees_and_blobs::WorktreeCleanSession<'a>,
    entries: Vec<git2::IndexEntry>,
}

impl RewrittenIndexStats<'_> {
    /// WHY: The caller still has the bytes. Reading 1,000 new files again took 3.3 to 5.7 s.
    pub(crate) fn add(&mut self, path: &str, bytes: &[u8], metadata: &std::fs::Metadata) {
        let Some(mut entry) = self.index.get_path(Path::new(path), 0) else {
            return;
        };
        let size = bytes.len() as u64;
        if metadata.len() != size || index_stat_matches_metadata(&entry, metadata, size) {
            return;
        }
        let unchanged = self
            .clean
            .clean_worktree_form(Path::new(path), bytes)
            .ok()
            .and_then(|clean| Oid::hash_object(git2::ObjectType::Blob, &clean).ok())
            .is_some_and(|oid| oid == entry.id);
        if unchanged {
            index_and_commit::populate_index_entry_stat(&mut entry, metadata);
            self.entries.push(entry);
        }
    }

    pub(crate) fn write(self) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:refresh-index");
        self.clean.finish()?;
        if self.entries.is_empty() {
            return Ok(());
        }
        let repo = self.repo;
        repo.with_index_transaction(|| {
            let index_error = |error| GitRepositoryError::Index(error_details(error));
            let mut index = repo._repository.index().map_err(index_error)?;
            for entry in &self.entries {
                index.add(entry).map_err(index_error)?;
            }
            index.write().map_err(index_error)
        })
    }
}

/// What the attributes of a path say about conversion.
#[derive(Clone, Copy, Eq, PartialEq)]
enum ConversionAttribute {
    Converts,
    /// `core.autocrlf` decides.
    TextUnspecified,
    Off,
}

pub(crate) struct WorktreeStatusNormalizer<'a> {
    repo: &'a GitRepository,
    index: Option<git2::Index>,
    filemode_enabled: Option<bool>,
    converts_line_endings: Option<bool>,
    attributes: Option<CheckoutAttrCache>,
    /// Results that worker threads found before the serial pass.
    prepared: HashMap<String, LibgitStatus>,
    exact_checks: usize,
    clean: trees_and_blobs::WorktreeCleanSession<'a>,
}

impl<'a> WorktreeStatusNormalizer<'a> {
    pub(crate) fn new(repo: &'a GitRepository) -> Self {
        Self {
            repo,
            index: None,
            filemode_enabled: None,
            converts_line_endings: None,
            attributes: None,
            prepared: HashMap::new(),
            exact_checks: 0,
            clean: trees_and_blobs::WorktreeCleanSession::new_read_only(repo),
        }
    }

    fn index(&mut self) -> Result<&git2::Index, GitRepositoryError> {
        if let Some(ref index) = self.index {
            return Ok(index);
        }
        let loaded = self
            .repo
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(self.index.insert(loaded))
    }

    fn filemode_enabled(&mut self) -> Result<bool, GitRepositoryError> {
        if let Some(enabled) = self.filemode_enabled {
            return Ok(enabled);
        }
        let enabled = self.repo.core_filemode_enabled()?;
        self.filemode_enabled = Some(enabled);
        Ok(enabled)
    }

    /// `core.autocrlf` converts every text file that has no attribute.
    fn converts_line_endings(&mut self) -> Result<bool, GitRepositoryError> {
        if let Some(converts) = self.converts_line_endings {
            return Ok(converts);
        }
        let converts = self.repo.autocrlf_converts()?;
        self.converts_line_endings = Some(converts);
        Ok(converts)
    }

    /// Normalizes edited files in worker threads. `normalize` then returns these results.
    ///
    /// A part that fails is left out, so `normalize` reports the error for the correct path.
    pub(crate) fn prepare_edited(&mut self, paths: &[String]) -> Result<(), GitRepositoryError> {
        let exact_checks = std::sync::atomic::AtomicUsize::new(0);
        let results = self.repo.map_in_workers(paths, |repository, paths| {
            let mut normalizer = WorktreeStatusNormalizer::new(repository);
            let results = paths
                .iter()
                .map(|path| {
                    normalizer
                        .normalize(Path::new(path), LibgitStatus::WT_MODIFIED)
                        .ok()
                })
                .collect::<Vec<_>>();
            exact_checks.fetch_add(
                normalizer.exact_checks,
                std::sync::atomic::Ordering::Relaxed,
            );
            Ok(match normalizer.finish() {
                Ok(()) => results,
                Err(_) => vec![None; paths.len()],
            })
        })?;
        // Each of these files needed libgit2 to read its attribute files.
        crate::perf::event("status:attribute-lookups", exact_checks.into_inner());
        self.prepared = paths
            .iter()
            .zip(results)
            .filter_map(|(path, status)| Some((path.clone(), status?)))
            .collect();
        Ok(())
    }

    pub(crate) fn normalize(
        &mut self,
        path: &Path,
        status: LibgitStatus,
    ) -> Result<LibgitStatus, GitRepositoryError> {
        if status == LibgitStatus::WT_MODIFIED {
            if let Some(status) = path.to_str().and_then(|path| self.prepared.get(path)) {
                return Ok(*status);
            }
        }
        self.normalize_with_admission(path, status, false)
    }

    pub(crate) fn normalize_with_admission(
        &mut self,
        path: &Path,
        mut status: LibgitStatus,
        enforce_clean_admission: bool,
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

        let repo = self.repo;
        let converts_line_endings = self.converts_line_endings()?;
        let has_no_attributes = self
            .attributes
            .get_or_insert_with(|| CheckoutAttrCache::new(repo, AttrCheckFlags::default()))
            .has_no_attribute_source(path);
        if !has_no_attributes && !enforce_clean_admission && self.is_surely_edited(path)? {
            return Ok(status);
        }
        let conversion = if has_no_attributes {
            ConversionAttribute::TextUnspecified
        } else {
            self.exact_checks += 1;
            repo.conversion_attribute(path)?
        };
        let has_conversion_attribute = conversion == ConversionAttribute::Converts;
        let only_line_endings =
            converts_line_endings && conversion == ConversionAttribute::TextUnspecified;
        let needs_normalization = has_conversion_attribute || only_line_endings;
        if !needs_normalization && !enforce_clean_admission {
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

        // WHY: Line-ending conversion only removes bytes, so a file that is smaller than its blob is a
        // real edit. A file of the same size can still be equal, because it can already have LF.
        if only_line_endings && !enforce_clean_admission {
            let (blob_size, _) = repo
                ._repository
                .odb()
                .and_then(|odb| odb.read_header(entry.id))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if metadata.len() < blob_size as u64 {
                return Ok(status);
            }
        }

        let filemode_changed = if self.filemode_enabled()? {
            #[cfg(unix)]
            let worktree_executable = {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let worktree_executable = false;
            worktree_executable != index_executable
        } else {
            false
        };
        if filemode_changed && !enforce_clean_admission {
            return Ok(status);
        }

        let bytes = match std::fs::read(&worktree_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(status),
            // Another program can lock the file. Git already reports it as modified.
            Err(_) if !enforce_clean_admission => return Ok(status),
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        let clean = self.clean.clean_worktree_form(path, &bytes)?;
        if filemode_changed || !needs_normalization {
            return Ok(status);
        }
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

    /// Finds an edit without an attribute lookup, when Git can change only line endings.
    fn is_surely_edited(&mut self, path: &Path) -> Result<bool, GitRepositoryError> {
        let Some(entry) = self.index()?.get_path(path, 0) else {
            return Ok(false);
        };
        let Some(root) = self.repo.info.worktree.as_deref() else {
            return Ok(false);
        };
        let full_path = root.join(path);
        if !matches!(entry.mode, 0o100644 | 0o100755)
            || !std::fs::symlink_metadata(&full_path).is_ok_and(|metadata| metadata.is_file())
            || !self.clean.only_line_endings(path)?
        {
            return Ok(false);
        }
        let Ok(bytes) = std::fs::read(&full_path) else {
            return Ok(false);
        };
        let Ok(blob) = self.repo._repository.find_blob(entry.id) else {
            return Ok(false);
        };
        Ok(bytes != blob.content() && trees_and_blobs::strip_crlf(&bytes) != blob.content())
    }

    pub(crate) fn finish(self) -> Result<(), GitRepositoryError> {
        self.clean.finish()
    }
}

/// Matches names without letter case, because Windows and macOS write `Name/a` into `name/`.
fn tree_occupies(
    repository: &Repository,
    tree: &git2::Tree<'_>,
    parts: &[String],
) -> Result<bool, git2::Error> {
    let Some((first, rest)) = parts.split_first() else {
        return Ok(true);
    };
    for entry in tree {
        if String::from_utf8_lossy(entry.name_bytes()).to_lowercase() != *first {
            continue;
        }
        if rest.is_empty() || entry.kind() != Some(git2::ObjectType::Tree) {
            return Ok(true);
        }
        if tree_occupies(repository, &repository.find_tree(entry.id())?, rest)? {
            return Ok(true);
        }
    }
    Ok(false)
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
        let _sample = crate::perf::sample("git:refresh-index");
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

    pub(crate) fn rewritten_index_stats(
        &self,
    ) -> Result<RewrittenIndexStats<'_>, GitRepositoryError> {
        Ok(RewrittenIndexStats {
            repo: self,
            index: self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?,
            clean: trees_and_blobs::WorktreeCleanSession::new_read_only(self),
            entries: Vec::new(),
        })
    }

    pub(crate) fn raw_worktree_status_entries(
        &self,
    ) -> Result<Vec<(String, LibgitStatus)>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:status");
        let mut options = StatusOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true);
        let fast_repo = self.open_fast_clean_status_repository()?;
        if fast_repo.is_some() {
            options.no_refresh(true);
        }
        let status_repo = fast_repo.as_ref().unwrap_or(&self._repository);
        let scan = crate::perf::sample("git:scan-worktree");
        let statuses = status_repo
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        drop(scan);
        crate::perf::event("git:changed-files", statuses.len());
        let mut raw_entries = Vec::with_capacity(statuses.len());
        for status_entry in statuses.iter() {
            let path = std::str::from_utf8(status_entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?
                .to_owned();
            raw_entries.push((path, status_entry.status()));
        }
        Ok(raw_entries)
    }

    pub(crate) fn normalize_raw_worktree_status(
        &self,
        raw_entries: Vec<(String, LibgitStatus)>,
        normalize: bool,
        enforce_clean_admission: bool,
    ) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        let mut entries = Vec::new();
        let mut normalizer = self.worktree_status_normalizer();

        for (path, raw_status) in raw_entries {
            let status = if normalize {
                normalizer.normalize_with_admission(
                    Path::new(&path),
                    raw_status,
                    enforce_clean_admission,
                )?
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

    pub(super) fn worktree_status_with_normalization(
        &self,
        normalize: bool,
    ) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        let raw_entries = self.raw_worktree_status_entries()?;
        self.normalize_raw_worktree_status(raw_entries, normalize, false)
    }

    /// Returns the paths that must stop a command from replacing the worktree with `incoming`.
    /// An untracked nested repository counts only when `incoming` would write to its directory.
    /// Pass `None` for a command that writes no worktree files.
    pub(crate) fn changes_blocking_update(
        &self,
        incoming: Option<Oid>,
    ) -> Result<Vec<String>, GitRepositoryError> {
        self.blocking_paths(self.worktree_status()?, incoming)
    }

    pub(crate) fn blocking_paths(
        &self,
        entries: Vec<WorktreeEntry>,
        incoming: Option<Oid>,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let mut paths = Vec::new();
        for entry in entries {
            let sidecar = entry.path == ".sd"
                || entry.path.starts_with(".sd/")
                || entry.path.starts_with(".sd\\");
            let changed =
                entry.conflicted || !entry.staged.is_empty() || !entry.worktree.is_empty();
            if entry.ignored || sidecar || !changed {
                continue;
            }
            if super::is_nested_repository_entry(&entry.path)
                && !incoming
                    .map(|commit| self.commit_occupies_directory(commit, &entry.path))
                    .transpose()?
                    .unwrap_or(false)
            {
                continue;
            }
            paths.push(entry.path);
        }
        Ok(paths)
    }

    fn commit_occupies_directory(
        &self,
        commit: Oid,
        directory: &str,
    ) -> Result<bool, GitRepositoryError> {
        let tree = self
            ._repository
            .find_commit(commit)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let parts = directory
            .trim_end_matches('/')
            .split('/')
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        tree_occupies(&self._repository, &tree, &parts)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub(super) fn worktree_status_for_checkout_admission(
        &self,
    ) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        let raw_entries = self.raw_worktree_status_entries()?;
        self.normalize_raw_worktree_status(raw_entries, true, true)
    }

    pub(crate) fn index_case_collision_groups(
        &self,
    ) -> Result<Vec<(String, BTreeSet<String>)>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        enum CaseSlot {
            SingleSameAsKey,
            Single(String),
            Multiple(BTreeSet<String>),
        }
        let mut by_folded: HashMap<String, CaseSlot> = HashMap::with_capacity(index.len());
        let mut collision_keys = Vec::new();
        for entry in index.iter() {
            let raw = String::from_utf8_lossy(&entry.path);
            let (folded, exact_opt) = if raw.is_ascii() && !raw.contains('\\') {
                if !raw.bytes().any(|byte| byte.is_ascii_uppercase()) {
                    (raw.into_owned(), None)
                } else {
                    let folded = raw.to_ascii_lowercase();
                    (folded, Some(raw.into_owned()))
                }
            } else {
                let exact = crate::workspace_paths::normalize_workspace_path_preserving_case(&raw);
                let folded = exact.to_lowercase();
                if exact == folded {
                    (folded, None)
                } else {
                    (folded, Some(exact))
                }
            };
            match by_folded.entry(folded) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(match exact_opt {
                        None => CaseSlot::SingleSameAsKey,
                        Some(exact) => CaseSlot::Single(exact),
                    });
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let folded_key = slot.key().clone();
                    let exact = exact_opt.unwrap_or_else(|| folded_key.clone());
                    match slot.get_mut() {
                        CaseSlot::SingleSameAsKey => {
                            if folded_key != exact {
                                let mut set = BTreeSet::new();
                                set.insert(folded_key.clone());
                                set.insert(exact);
                                *slot.get_mut() = CaseSlot::Multiple(set);
                                collision_keys.push(folded_key);
                            }
                        }
                        CaseSlot::Single(first) => {
                            if *first != exact {
                                let mut set = BTreeSet::new();
                                set.insert(std::mem::take(first));
                                set.insert(exact);
                                *slot.get_mut() = CaseSlot::Multiple(set);
                                collision_keys.push(folded_key);
                            }
                        }
                        CaseSlot::Multiple(set) => {
                            set.insert(exact);
                        }
                    }
                }
            }
        }
        let mut groups = Vec::with_capacity(collision_keys.len());
        for key in collision_keys {
            if let Some(CaseSlot::Multiple(paths)) = by_folded.remove(&key) {
                groups.push((key, paths));
            }
        }
        Ok(groups)
    }

    pub(crate) fn worktree_status_normalizer(&self) -> WorktreeStatusNormalizer<'_> {
        WorktreeStatusNormalizer::new(self)
    }

    pub(crate) fn core_filemode_enabled(&self) -> Result<bool, GitRepositoryError> {
        match self.local_config_value("core.filemode")? {
            None => Ok(!cfg!(windows)),
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "" | "true" | "yes" | "on" | "1" => Ok(true),
                "false" | "no" | "off" | "0" => Ok(false),
                _ => Err(malformed_checkout_config("core.filemode", &value)),
            },
        }
    }

    /// Counts the unchanged-size files that libgit2 reads in every scan, because the size and time in
    /// the index are not from the file on disk. It runs only to explain a slow scan in a report.
    pub(super) fn count_unsure_files(&self) -> Result<(), GitRepositoryError> {
        let Some(worktree) = self.info.worktree.as_deref() else {
            return Ok(());
        };
        let filemode_enabled = self.core_filemode_enabled()?;
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let entries = index.iter().collect::<Vec<_>>();
        let sizes = crate::parallel::map_ordered(&entries, |entry| {
            is_fast_clean_candidate_mismatched(entry, worktree, filemode_enabled)
                .filter(|size| entry.file_size == 0 || u64::from(entry.file_size) == *size)
        });
        let sizes = sizes.into_iter().flatten();
        crate::perf::event("status:files-read-again", sizes.clone().count());
        crate::perf::event(
            "status:bytes-read-again",
            usize::try_from(sizes.sum::<u64>()).unwrap_or(usize::MAX),
        );
        Ok(())
    }

    /// Returns a fresh read-only `git2::Repository` whose in-memory index marks
    /// provably unchanged tracked files `VALID` (assume-unchanged) without
    /// writing `.git/index`. Callers must set `StatusOptions::no_refresh(true)`
    /// or pass the returned repository's `index()` directly so libgit2 does not
    /// reload `.git/index` from disk.
    pub(crate) fn open_fast_clean_status_repository(
        &self,
    ) -> Result<Option<git2::Repository>, GitRepositoryError> {
        self.open_fast_clean_status_repository_with_thresholds(
            FAST_CLEAN_INDEX_MIN_ENTRIES,
            FAST_CLEAN_INDEX_MIN_MISMATCHED,
        )
    }

    pub(crate) fn open_fast_clean_status_repository_with_thresholds(
        &self,
        min_entries: usize,
        min_mismatched: usize,
    ) -> Result<Option<git2::Repository>, GitRepositoryError> {
        let Some(worktree) = self.info.worktree.as_deref() else {
            return Ok(None);
        };
        let disk_index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let entry_count = disk_index.len();
        if entry_count < min_entries {
            return Ok(None);
        }
        let filemode_enabled = self.core_filemode_enabled()?;
        // WHY: On fresh indices (clean or a small dirty set), a 64-entry strided probe
        // rejects the parallel fast-clean path in <1 ms instead of statting every tracked file.
        if min_mismatched >= 32 && entry_count >= min_mismatched * 4 {
            let step = (entry_count / FAST_CLEAN_INDEX_PROBE_SAMPLES).max(1);
            let mut probe_hits = 0usize;
            let mut idx = step / 2;
            while idx < entry_count {
                if let Some(entry) = disk_index.get(idx) {
                    if is_fast_clean_candidate_mismatched(&entry, worktree, filemode_enabled)
                        .is_some()
                    {
                        probe_hits += 1;
                        if probe_hits >= FAST_CLEAN_INDEX_PROBE_MIN_HITS {
                            break;
                        }
                    }
                }
                idx += step;
            }
            crate::perf::event("status:sampled-files-changed", probe_hits);
            if probe_hits < FAST_CLEAN_INDEX_PROBE_MIN_HITS {
                return Ok(None);
            }
        }
        let mut phases = crate::perf::Steps::start("status:stat-tracked");
        let entries: Vec<git2::IndexEntry> = disk_index.iter().collect();
        drop(disk_index);

        let n_threads = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(4)
            .clamp(1, FAST_CLEAN_INDEX_MAX_THREADS);
        let chunk_size = entries.len().div_ceil(n_threads).max(1);

        let mut mismatched: Vec<(usize, u64)> = Vec::new();
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for (chunk_idx, e_chunk) in entries.chunks(chunk_size).enumerate() {
                let base_idx = chunk_idx * chunk_size;
                handles.push(scope.spawn(move || {
                    let mut local = Vec::new();
                    for (offset, entry) in e_chunk.iter().enumerate() {
                        if let Some(disk_len) =
                            is_fast_clean_candidate_mismatched(entry, worktree, filemode_enabled)
                        {
                            local.push((base_idx + offset, disk_len));
                        }
                    }
                    local
                }));
            }
            for handle in handles {
                if let Ok(local) = handle.join() {
                    mismatched.extend(local);
                }
            }
        });

        if mismatched.len() < min_mismatched {
            return Ok(None);
        }

        phases.next("status:select-hash-candidates");
        // INVARIANT: Track case-folded path multiplicity so a case-insensitive index never
        // overwrites one colliding spelling when updating VALID flags.
        let mut folded_counts: HashMap<String, usize> = HashMap::with_capacity(entries.len());
        for entry in &entries {
            if let Ok(path) = std::str::from_utf8(&entry.path) {
                let folded = if path.is_ascii() {
                    path.to_ascii_lowercase()
                } else {
                    path.to_lowercase()
                };
                *folded_counts.entry(folded).or_insert(0) += 1;
            }
        }
        mismatched.retain(|&(idx, _)| {
            std::str::from_utf8(&entries[idx].path)
                .ok()
                .and_then(|path| {
                    let folded = if path.is_ascii() {
                        path.to_ascii_lowercase()
                    } else {
                        path.to_lowercase()
                    };
                    folded_counts.get(&folded).copied()
                })
                .is_some_and(|count| count == 1)
        });
        drop(folded_counts);

        if mismatched.len() < min_mismatched {
            return Ok(None);
        }

        /* WHY: Never mark staged-new or staged-modified entries VALID because libgit2's
        diff_delta__from_one suppresses GIT_INDEX_ENTRY_VALID entries from tree-to-index status. */
        let Ok(head_tree) = self._repository.head().and_then(|head| head.peel_to_tree()) else {
            return Ok(None);
        };
        let mut head_directories = HashMap::new();

        /* WHY: Filter by HEAD parity and ODB blob length so staged entries and smudged LFS or size-changed files are never hashed or marked VALID. */
        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let candidates: Vec<(usize, u64)> = mismatched
            .into_iter()
            .filter(|&(idx, disk_len)| {
                let entry = &entries[idx];
                let matches_head = std::str::from_utf8(&entry.path).ok().is_some_and(|rel| {
                    let (parent, name) = rel.rsplit_once('/').unwrap_or(("", rel));
                    let tree = if parent.is_empty() {
                        Some(&head_tree)
                    } else {
                        head_directories
                            .entry(parent.to_owned())
                            .or_insert_with(|| {
                                head_tree
                                    .get_path(Path::new(parent))
                                    .ok()
                                    .and_then(|entry| self._repository.find_tree(entry.id()).ok())
                            })
                            .as_ref()
                    };
                    tree.and_then(|tree| tree.get_name(name))
                        .is_some_and(|tree_entry| {
                            tree_entry.id() == entry.id
                                && tree_entry.filemode() as u32 == entry.mode
                        })
                });
                matches_head
                    && odb
                        .read_header(entry.id)
                        .ok()
                        .is_some_and(|(blob_len, kind)| {
                            kind == git2::ObjectType::Blob && blob_len as u64 == disk_len
                        })
            })
            .collect();
        drop(head_directories);
        drop(head_tree);
        drop(odb);

        if candidates.is_empty() {
            return Ok(None);
        }

        /* INVARIANT: Mark VALID only when bytes contain neither `\r` nor `$Id:`,
        guaranteeing built-in CRLF and ident filters are the identity. */
        crate::perf::event("status:hash-candidates", candidates.len());
        phases.next("status:hash-in-parallel");
        let hash_chunk = candidates.len().div_ceil(n_threads).max(1);
        let mut clean_mask = vec![false; entries.len()];
        let mut clean_count = 0usize;
        std::thread::scope(|scope| {
            let entries_ref = &entries;
            let mut handles = Vec::new();
            for chunk in candidates.chunks(hash_chunk) {
                handles.push(scope.spawn(move || {
                    let mut buf = vec![0u8; FAST_CLEAN_HASH_BUF_BYTES];
                    let mut local_clean = Vec::new();
                    for &(idx, disk_len) in chunk {
                        let entry = &entries_ref[idx];
                        let Ok(rel) = std::str::from_utf8(&entry.path) else {
                            continue;
                        };
                        let Ok(mut file) = std::fs::File::open(worktree.join(rel)) else {
                            continue;
                        };
                        let mut hasher = Sha1::new();
                        hasher.update(format!("blob {disk_len}\0").as_bytes());
                        let mut read_ok = true;
                        let mut read_total = 0u64;
                        let mut has_cr = false;
                        let mut id_state: u8 = 0;
                        let mut has_ident = false;
                        loop {
                            match file.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    let slice = &buf[..n];
                                    hasher.update(slice);
                                    if !has_cr && slice.contains(&b'\r') {
                                        has_cr = true;
                                    }
                                    if !has_ident {
                                        for &byte in slice {
                                            id_state = match (id_state, byte) {
                                                (_, b'$') => 1,
                                                (1, b'I') => 2,
                                                (2, b'd') => 3,
                                                (3, b':') => {
                                                    has_ident = true;
                                                    0
                                                }
                                                _ => 0,
                                            };
                                        }
                                    }
                                    read_total += n as u64;
                                }
                                Err(_) => {
                                    read_ok = false;
                                    break;
                                }
                            }
                        }
                        if read_ok && read_total == disk_len && !has_cr && !has_ident {
                            let digest = hasher.finalize();
                            if digest.as_slice() == entry.id.as_bytes() {
                                local_clean.push(idx);
                            }
                        }
                    }
                    local_clean
                }));
            }
            for handle in handles {
                if let Ok(local_clean) = handle.join() {
                    for idx in local_clean {
                        clean_mask[idx] = true;
                        clean_count += 1;
                    }
                }
            }
        });

        if clean_count == 0 {
            return Ok(None);
        }

        /* INVARIANT: Mark verified-clean entries VALID only in an independent in-memory index, never written to disk. */
        let temp_repo = git2::Repository::open(self._repository.path())
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut temp_index = temp_repo
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for (mut entry, is_clean) in entries.into_iter().zip(clean_mask) {
            if !is_clean {
                continue;
            }
            entry.flags |= git2::IndexEntryFlag::VALID.bits();
            temp_index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        temp_repo
            .set_index(&mut temp_index)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(Some(temp_repo))
    }

    fn autocrlf_converts(&self) -> Result<bool, GitRepositoryError> {
        let config = self
            ._repository
            .config()
            .and_then(|mut config| config.snapshot())
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        // An invalid value converts nothing here. Checkout reports it.
        Ok(crate::checkout_form::AutoCrlfPolicy::parse_config(
            config.get_string("core.autocrlf").ok().as_deref(),
        )
        .is_ok_and(|policy| policy != crate::checkout_form::AutoCrlfPolicy::Disabled))
    }

    fn conversion_attribute(&self, path: &Path) -> Result<ConversionAttribute, GitRepositoryError> {
        const NAMES: [&str; 4] = ["working-tree-encoding", "filter", "text", "eol"];
        let values = self
            ._repository
            .get_attr_many_bytes(path, &NAMES, AttrCheckFlags::default())
            .map_err(|error| GitRepositoryError::Attributes(error_details(error)))?;
        let attr = |idx: usize| AttrValue::from_bytes(values.get(idx).copied().flatten());
        let converts = parse_checkout_encoding_attr(attr(0))?.is_some()
            || matches!(attr(1), AttrValue::String(_) | AttrValue::Bytes(_))
            || !matches!(attr(2), AttrValue::Unspecified | AttrValue::False)
            || !matches!(attr(3), AttrValue::Unspecified | AttrValue::False);
        Ok(if converts {
            ConversionAttribute::Converts
        } else if attr(2) == AttrValue::Unspecified {
            ConversionAttribute::TextUnspecified
        } else {
            ConversionAttribute::Off
        })
    }

    pub(crate) fn staged_index_entries(&self) -> Result<Vec<GitIndexEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:diff-index");
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        // WHY: Reload from disk if an atomic index transaction replaced .git/index after caching.
        index
            .read(false)
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut conflicted = BTreeSet::new();
        if index.has_conflicts() {
            let conflicts = index
                .conflicts()
                .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
            for conflict in conflicts {
                let conflict =
                    conflict.map_err(|error| GitRepositoryError::Status(error_details(error)))?;
                for side in [conflict.ancestor, conflict.our, conflict.their]
                    .into_iter()
                    .flatten()
                {
                    let path = std::str::from_utf8(&side.path)
                        .map(str::to_owned)
                        .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                    conflicted.insert(path);
                }
            }
        }
        let head_tree = match self.optional_head_commit()? {
            Some(commit_oid) => Some(
                self._repository
                    .find_commit(commit_oid)
                    .and_then(|commit| commit.tree())
                    .map_err(|error| GitRepositoryError::Status(error_details(error)))?,
            ),
            None => None,
        };
        if conflicted.is_empty() {
            match head_tree.as_ref() {
                None if index.is_empty() => return Ok(Vec::new()),
                Some(tree)
                    if trees_and_blobs::index_matches_tree_exact(
                        &self._repository,
                        tree,
                        &index,
                    )? =>
                {
                    return Ok(Vec::new());
                }
                _ => {}
            }
        }
        let mut diff_options = git2::DiffOptions::new();
        diff_options.include_typechange(true);
        let diff = self
            ._repository
            .diff_tree_to_index(head_tree.as_ref(), Some(&index), Some(&mut diff_options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut entries = conflicted
            .iter()
            .map(|path| GitIndexEntry {
                path: path.clone(),
                oid: git2::Oid::ZERO_SHA1,
                mode: 0,
                stage: 1,
            })
            .collect::<Vec<_>>();
        let mut seen_staged = BTreeSet::new();
        for delta in diff.deltas() {
            if matches!(
                delta.status(),
                git2::Delta::Unmodified | git2::Delta::Conflicted | git2::Delta::Ignored
            ) {
                continue;
            }
            let raw_path = delta
                .new_file()
                .path_bytes()
                .or_else(|| delta.old_file().path_bytes());
            let Some(raw_path) = raw_path else {
                continue;
            };
            let path = std::str::from_utf8(raw_path)
                .map(str::to_owned)
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            if conflicted.contains(&path) || !seen_staged.insert(path.clone()) {
                continue;
            }
            entries.push(GitIndexEntry {
                path,
                oid: git2::Oid::ZERO_SHA1,
                mode: 0,
                stage: 0,
            });
        }
        Ok(entries)
    }

    pub(crate) fn staged_index_paths(&self) -> Result<Vec<String>, GitRepositoryError> {
        let mut paths = self
            .staged_index_entries()?
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    pub(crate) fn worktree_diff_paths_scoped(
        &self,
        commit: Oid,
        paths: &[&str],
    ) -> Result<BTreeSet<String>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:diff-worktree");
        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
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
        let filemode_enabled = self.core_filemode_enabled()?;
        let mut clean_session = trees_and_blobs::WorktreeCleanSession::new_read_only(self);
        let mut changed = BTreeSet::new();
        let mut fallback_paths = Vec::new();
        // WHY: libgit2's diff_tree_to_workdir with include_untracked walks the entire worktree
        // even when pathspecs are provided. Compare regular tracked blobs directly in O(|paths|)
        // and fall back to libgit2 only for non-regular, untracked, or unreadable paths.
        for &path in paths {
            let path_ref = Path::new(path);
            let Ok(entry) = tree.get_path(path_ref) else {
                fallback_paths.push(path);
                continue;
            };
            if entry.kind() != Some(git2::ObjectType::Blob)
                || !matches!(entry.filemode(), 0o100644 | 0o100755)
            {
                fallback_paths.push(path);
                continue;
            }
            let worktree_path = worktree.join(path_ref);
            let metadata = match std::fs::symlink_metadata(&worktree_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    changed.insert(path.to_owned());
                    continue;
                }
                Err(_) => {
                    fallback_paths.push(path);
                    continue;
                }
            };
            if !metadata.file_type().is_file() {
                changed.insert(path.to_owned());
                continue;
            }
            if filemode_enabled {
                #[cfg(unix)]
                let worktree_executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let worktree_executable = false;
                if worktree_executable != (entry.filemode() == 0o100755) {
                    changed.insert(path.to_owned());
                    continue;
                }
            }
            let bytes = match std::fs::read(&worktree_path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    changed.insert(path.to_owned());
                    continue;
                }
                Err(_) => {
                    fallback_paths.push(path);
                    continue;
                }
            };
            let Ok(cleaned) = clean_session.clean_worktree_form(path_ref, &bytes) else {
                fallback_paths.push(path);
                continue;
            };
            let Ok(blob_oid) = git2::Oid::hash_object(git2::ObjectType::Blob, &cleaned) else {
                fallback_paths.push(path);
                continue;
            };
            if blob_oid != entry.id() {
                changed.insert(path.to_owned());
            }
        }
        clean_session.finish()?;
        if fallback_paths.is_empty() {
            return Ok(changed);
        }
        let mut options = git2::DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .disable_pathspec_match(true);
        for path in fallback_paths {
            options.pathspec(path);
        }
        let diff = self
            ._repository
            .diff_tree_to_workdir(Some(&tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        for delta in diff.deltas() {
            let delta_path = delta
                .new_file()
                .path()
                .or_else(|| delta.old_file().path())
                .ok_or(GitRepositoryError::NonUtf8Path)
                .and_then(|path| {
                    path.to_str()
                        .map(str::to_owned)
                        .ok_or(GitRepositoryError::NonUtf8Path)
                })?;
            changed.insert(delta_path);
        }
        Ok(changed)
    }

    /// Returns `Ok(true)` only when no staged, conflicted, or worktree change in
    /// `self` can collide with any path in `footprint` (exact, ancestor, or descendant).
    /// Any uncertainty or non-regular entry returns `Ok(false)` so callers fall back to
    /// a full `worktree_status()` scan.
    pub(crate) fn origin_footprint_is_clean(
        &self,
        footprint: &[String],
    ) -> Result<bool, GitRepositoryError> {
        if footprint.is_empty() {
            return Ok(true);
        }
        let Some(worktree) = self.info.worktree.as_deref() else {
            return Ok(false);
        };
        let Some(head_oid) = self.optional_head_commit()? else {
            return Ok(false);
        };
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        if index.has_conflicts() {
            return Ok(false);
        }
        let tree = self
            ._repository
            .find_commit(head_oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let filemode_enabled = self.core_filemode_enabled()?;
        let ita_bit = git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits();
        let mut clean_session = trees_and_blobs::WorktreeCleanSession::new_read_only(self);
        for raw_path in footprint {
            let normalized = raw_path.replace('\\', "/");
            let path = normalized.trim_end_matches('/');
            if path.is_empty() {
                clean_session.finish()?;
                return Ok(false);
            }
            for (slash_idx, _) in path.match_indices('/') {
                let ancestor = &path[..slash_idx];
                if index.get_path(Path::new(ancestor), 0).is_some() {
                    clean_session.finish()?;
                    return Ok(false);
                }
                match std::fs::symlink_metadata(worktree.join(ancestor)) {
                    Ok(meta) if meta.is_dir() => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    _ => {
                        clean_session.finish()?;
                        return Ok(false);
                    }
                }
            }
            let dir_prefix = format!("{path}/");
            if index_has_prefix(&index, dir_prefix.as_bytes()) {
                clean_session.finish()?;
                return Ok(false);
            }
            let path_ref = Path::new(path);
            let worktree_path = worktree.join(path_ref);
            match tree.get_path(path_ref) {
                Ok(entry) => {
                    if entry.kind() != Some(git2::ObjectType::Blob)
                        || !matches!(entry.filemode(), 0o100644 | 0o100755)
                    {
                        clean_session.finish()?;
                        return Ok(false);
                    }
                    let Some(idx_entry) = index.get_path(path_ref, 0) else {
                        clean_session.finish()?;
                        return Ok(false);
                    };
                    if (idx_entry.flags & 0x3000) != 0
                        || (idx_entry.flags_extended & ita_bit) != 0
                        || idx_entry.id != entry.id()
                        || idx_entry.mode != entry.filemode() as u32
                    {
                        clean_session.finish()?;
                        return Ok(false);
                    }
                    let Ok(metadata) = std::fs::symlink_metadata(&worktree_path) else {
                        clean_session.finish()?;
                        return Ok(false);
                    };
                    if !metadata.file_type().is_file() {
                        clean_session.finish()?;
                        return Ok(false);
                    }
                    if filemode_enabled {
                        #[cfg(unix)]
                        let worktree_executable = {
                            use std::os::unix::fs::PermissionsExt;
                            metadata.permissions().mode() & 0o111 != 0
                        };
                        #[cfg(not(unix))]
                        let worktree_executable = false;
                        if worktree_executable != (entry.filemode() == 0o100755) {
                            clean_session.finish()?;
                            return Ok(false);
                        }
                    }
                    let Ok(bytes) = std::fs::read(&worktree_path) else {
                        clean_session.finish()?;
                        return Ok(false);
                    };
                    let Ok(cleaned) = clean_session.clean_worktree_form(path_ref, &bytes) else {
                        clean_session.finish()?;
                        return Ok(false);
                    };
                    let Ok(blob_oid) = git2::Oid::hash_object(git2::ObjectType::Blob, &cleaned)
                    else {
                        clean_session.finish()?;
                        return Ok(false);
                    };
                    if blob_oid != entry.id() {
                        clean_session.finish()?;
                        return Ok(false);
                    }
                }
                Err(_) => {
                    if index.get_path(path_ref, 0).is_some() {
                        clean_session.finish()?;
                        return Ok(false);
                    }
                    match std::fs::symlink_metadata(&worktree_path) {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        _ => {
                            clean_session.finish()?;
                            return Ok(false);
                        }
                    }
                }
            }
        }
        clean_session.finish()?;
        Ok(true)
    }

    pub(crate) fn staged_index_issues(
        &self,
    ) -> Result<Vec<(String, &'static str)>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:status");
        let statuses = self
            ._repository
            .statuses(None)
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut issues = Vec::new();
        let mut normalizer = self.worktree_status_normalizer();
        for entry in statuses.iter() {
            if staged_index_issue(entry.status()).is_none() {
                continue;
            }
            let path = std::str::from_utf8(entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            // Conversion can make a file differ from its staged content without an edit.
            let status = normalizer.normalize(Path::new(path), entry.status())?;
            if let Some(issue) = staged_index_issue(status) {
                issues.push((path.to_owned(), issue));
            }
        }
        normalizer.finish()?;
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

    /// Finds one worktree by its path and opens only that one.
    ///
    /// WHY: `list_worktrees` opens every worktree, and hook inspection runs in most commands.
    pub(crate) fn find_worktree_at(
        &self,
        matches: impl Fn(&Path) -> bool,
    ) -> Result<Option<GitWorktreeInfo>, GitRepositoryError> {
        let reference_error = |error| GitRepositoryError::Reference(error_details(error));
        let mut found = self
            ._repository
            .commondir()
            .parent()
            .filter(|main| matches(main))
            .map(Path::to_path_buf);
        if found.is_none() {
            let names = self._repository.worktrees().map_err(reference_error)?;
            for name in &names {
                let Some(name) = name.map_err(reference_error)? else {
                    continue;
                };
                let worktree = match self._repository.find_worktree(name) {
                    Ok(worktree) => worktree,
                    Err(error) if error.code() == ErrorCode::NotFound => continue,
                    Err(error) => return Err(reference_error(error)),
                };
                if matches(worktree.path()) {
                    found = Some(worktree.path().to_path_buf());
                    break;
                }
            }
        }
        let Some(path) = found else {
            return Ok(None);
        };
        match open_native_repository(&path) {
            Ok(repository) => read_worktree_info(&repository, path).map(Some),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(reference_error(error)),
        }
    }

    pub fn worktree_add_detached<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:add-worktree");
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
        let _sample = crate::perf::sample("git:add-worktree");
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
                let worker_root = path.to_path_buf();
                let report = crate::worktree_cow::materialize_worktree_with_backend(
                    &self._repository,
                    linked_git.native_repository(),
                    path,
                    target,
                    validated_sparse.as_deref(),
                    || {
                        let worker_git = GitRepository::discover(&worker_root)
                            .map_err(|error| error.to_string())?;
                        Ok(move |oid, rel_path: &Path| {
                            worker_git
                                .read_blob_checkout_worktree_form(oid, rel_path)
                                .map_err(|error| error.to_string())
                        })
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
        let _sample = crate::perf::sample("git:add-worktree");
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

            remove_worktree_contents_parallel(worktree.path());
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
        let _sample = crate::perf::sample("git:checkout");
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

fn index_stat_matches_metadata(
    entry: &git2::IndexEntry,
    meta: &std::fs::Metadata,
    disk_len: u64,
) -> bool {
    if entry.mtime.seconds() == 0 || entry.file_size as u64 != disk_len {
        return false;
    }
    let Some(mtime) = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
    else {
        return false;
    };
    if mtime.as_secs() as i32 != entry.mtime.seconds() {
        return false;
    }
    if entry.mtime.nanoseconds() != 0 && mtime.subsec_nanos() != entry.mtime.nanoseconds() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.ctime() as i32 == entry.ctime.seconds()
            && (entry.ctime.nanoseconds() == 0
                || meta.ctime_nsec() as u32 == entry.ctime.nanoseconds())
    }
    #[cfg(not(unix))]
    {
        let Some(ctime) = meta
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        else {
            return false;
        };
        ctime.as_secs() as i32 == entry.ctime.seconds()
            && (entry.ctime.nanoseconds() == 0 || ctime.subsec_nanos() == entry.ctime.nanoseconds())
    }
}

/// Removes non-`.git` entries inside a verified worktree directory in parallel before `libgit2`
/// prunes the empty worktree root and admin directory.
fn remove_worktree_contents_parallel(worktree_root: &Path) {
    let _sample = crate::perf::sample("file:remove-tree");
    let Ok(meta) = std::fs::symlink_metadata(worktree_root) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(worktree_root) else {
        return;
    };

    let mut top_dirs: Vec<PathBuf> = Vec::new();
    let mut work_items: Vec<(PathBuf, bool)> = Vec::new();
    for entry in read_dir.flatten() {
        if entry.file_name() == ".git" {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_real_dir = file_type.is_dir() && !file_type.is_symlink();
        if is_real_dir {
            top_dirs.push(entry.path());
        } else {
            work_items.push((entry.path(), false));
        }
    }

    // WHY: Repos with a single root directory (e.g., `src/`) still parallelize by expanding one level.
    let mut deferred_parents: Vec<PathBuf> = Vec::new();
    if top_dirs.len() < 8 {
        for dir in top_dirs {
            if let Ok(sub_entries) = std::fs::read_dir(&dir) {
                for sub in sub_entries.flatten() {
                    if let Ok(ft) = sub.file_type() {
                        work_items.push((sub.path(), ft.is_dir() && !ft.is_symlink()));
                    }
                }
                deferred_parents.push(dir);
            } else {
                work_items.push((dir, true));
            }
        }
    } else {
        for dir in top_dirs {
            work_items.push((dir, true));
        }
    }

    if work_items.len() < 4 {
        return;
    }

    let worker_count = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(4)
        .clamp(1, 8)
        .min(work_items.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let work_items = &work_items;
            let next = &next;
            scope.spawn(move || loop {
                let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if idx >= work_items.len() {
                    break;
                }
                let (path, is_dir) = &work_items[idx];
                remove_entry_best_effort(path, *is_dir);
            });
        }
    });

    for dir in deferred_parents {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn remove_entry_best_effort(path: &Path, is_dir: bool) {
    let result = if is_dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if let Err(error) = result {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            clear_readonly_recursive(path);
            let _ = if is_dir {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
        }
    }
}

fn clear_readonly_recursive(path: &Path) {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return;
    };
    if metadata.file_type().is_symlink() {
        return;
    }
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        {
            permissions.set_readonly(!permissions.readonly());
        }
        let _ = std::fs::set_permissions(path, permissions);
    }
    if metadata.is_dir() {
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                clear_readonly_recursive(&entry.path());
            }
        }
    }
}

fn index_has_prefix(index: &git2::Index, prefix: &[u8]) -> bool {
    let mut lo = 0usize;
    let mut hi = index.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match index.get(mid) {
            Some(entry) if entry.path.as_slice() < prefix => lo = mid + 1,
            Some(_) => hi = mid,
            None => return true,
        }
    }
    index
        .get(lo)
        .is_some_and(|entry| entry.path.starts_with(prefix))
}
