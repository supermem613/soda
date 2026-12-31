//! Worktree status with moves paired by content.
//!
//! WHY: libgit2 compares each new file with up to 1,000 deleted files. That is slow for a large
//! move, and it reports the files after the first 1,000 as separate adds and deletes. Files with
//! equal content are paired here by hash. Moved and edited files are paired here by similarity.
//! libgit2 compares only staged files and files whose type changed.

mod pairing;
mod similarity;
mod tree_moves;

use self::pairing::{total_bytes, Added, Deleted};
use self::similarity::Signature;
use super::*;
use git2::{Status, StatusOptions};
use std::collections::{HashMap, HashSet, VecDeque};

pub(crate) use self::tree_moves::TreeDelta;

pub(crate) struct RenameStatusEntry {
    /// The current path, which is the destination of a move. An error describes a path that is
    /// not UTF-8.
    pub(crate) path: Result<String, String>,
    pub(crate) status: Status,
    pub(crate) moved_from: Option<String>,
}

struct ScannedEntry {
    raw_path: Vec<u8>,
    head_to_index: (Oid, Oid),
    deleted_blob: Oid,
    regular: bool,
    entry: RenameStatusEntry,
}

/// A new file, read one time for all comparisons.
struct NewFile {
    /// The position in the scanned list.
    index: usize,
    path: String,
    size: u64,
    exact: Option<Oid>,
    /// The blob ID after CRLF becomes LF, for a file that contains CRLF.
    unix_lines: Option<Oid>,
    signature: Signature,
}

/// A scan of 7,000 files took 60 ms, and of 21,000 files 100 ms. A slower scan reads files again.
const SLOW_SCAN: std::time::Duration = std::time::Duration::from_millis(500);

/// Measured on Windows: a worker needs about 10 ms to open the repository, and one file needs
/// 0.1 ms to 1 ms.
const MIN_FILES_PER_WORKER: usize = 32;
/// The status hash pass measured 8 threads as faster than 16.
const MAX_WORKERS: usize = 8;

impl GitRepository {
    /// Applies `work` to parts of the list and returns the results in input order.
    ///
    /// WHY: A libgit2 repository cannot be shared between threads, so each worker opens its own.
    pub(crate) fn map_in_workers<T: Sync, R: Send>(
        &self,
        items: &[T],
        work: impl Fn(&GitRepository, &[T]) -> Result<Vec<R>, GitRepositoryError> + Sync,
    ) -> Result<Vec<R>, GitRepositoryError> {
        let workers = std::thread::available_parallelism()
            .map_or(1, |count| count.get())
            .min(MAX_WORKERS)
            .min(items.len() / MIN_FILES_PER_WORKER);
        if workers < 2 {
            return work(self, items);
        }
        let root = self.info.worktree.as_deref().unwrap_or(&self.info.git_dir);
        let work = &work;
        std::thread::scope(|scope| {
            let handles = items
                .chunks(items.len().div_ceil(workers))
                .map(|part| scope.spawn(move || work(&GitRepository::open(root)?, part)))
                .collect::<Vec<_>>();
            let mut results = Vec::with_capacity(items.len());
            for handle in handles {
                match handle.join() {
                    Ok(part) => results.extend(part?),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            Ok(results)
        })
    }

    /// Lists changed files. With `pathspecs`, only those literal paths are scanned.
    pub(crate) fn rename_status_entries(
        &self,
        pathspecs: Option<&[String]>,
    ) -> Result<Vec<RenameStatusEntry>, GitRepositoryError> {
        let fast_repo = if pathspecs.is_some() {
            None
        } else {
            self.open_fast_clean_status_repository()?
        };
        let repository = fast_repo.as_ref().unwrap_or(&self._repository);
        let options = || {
            let mut options = StatusOptions::new();
            options.include_untracked(true).recurse_untracked_dirs(true);
            if fast_repo.is_some() {
                options.no_refresh(true);
            }
            options
        };
        let mut phases = crate::perf::Steps::start("status:compare-index");
        let mut plain = options();
        // WHY: One scan for both comparisons hides which one is slow.
        if pathspecs.is_none() && index_equals_head(repository, fast_repo.is_none())? {
            plain.show(git2::StatusShow::Workdir);
        }
        if let Some(specs) = pathspecs {
            plain.disable_pathspec_match(true);
            for spec in specs {
                plain.pathspec(spec);
            }
        }
        phases.next("status:scan-worktree");
        let started = std::time::Instant::now();
        let mut scanned = scan(repository, &mut plain)?;
        if crate::perf::is_recording() && started.elapsed() > SLOW_SCAN {
            phases.next("status:explain-slow-scan");
            self.count_unsure_files()?;
        }
        let count = |status: Status| {
            scanned
                .iter()
                .filter(|item| item.entry.status == status)
                .count()
        };
        crate::perf::event("status:new-files", count(Status::WT_NEW));
        crate::perf::event("status:deleted-files", count(Status::WT_DELETED));
        crate::perf::event("status:edited-files", count(Status::WT_MODIFIED));

        phases.next("status:pair-moves");
        let mut sources = HashSet::new();
        self.pair_staged_moves(&mut scanned, &mut sources);
        let new_files = self.pair_worktree_moves(&mut scanned, &mut sources)?;
        phases.next("status:compare-edited-moves");
        let compared = self.pair_edited_worktree_moves(&mut scanned, &mut sources, new_files)?;
        let mut index = 0;
        scanned.retain(|_| {
            index += 1;
            !sources.contains(&(index - 1))
        });

        let is_open = |item: &ScannedEntry| {
            item.regular
                && !(compared && matches!(item.entry.status, Status::WT_NEW | Status::WT_DELETED))
        };
        let any = |flags: Status| {
            scanned
                .iter()
                .any(|item| is_open(item) && item.entry.status.intersects(flags))
        };
        let staged =
            any(Status::INDEX_DELETED | Status::INDEX_TYPECHANGE) && any(Status::INDEX_NEW);
        let worktree = any(Status::WT_DELETED | Status::WT_TYPECHANGE) && any(Status::WT_NEW);
        if !staged && !worktree {
            return Ok(scanned.into_iter().map(|item| item.entry).collect());
        }

        phases.next("status:compare-other-moves");
        let unpaired = Status::INDEX_NEW
            | Status::INDEX_DELETED
            | Status::INDEX_TYPECHANGE
            | Status::WT_NEW
            | Status::WT_DELETED
            | Status::WT_TYPECHANGE;
        let mut similar = options();
        similar
            .renames_head_to_index(true)
            .renames_index_to_workdir(true)
            .disable_pathspec_match(true);
        let mut entries = Vec::with_capacity(scanned.len());
        for item in scanned {
            if is_open(&item) && item.entry.status.intersects(unpaired) {
                similar.pathspec(item.raw_path);
            } else {
                entries.push(item.entry);
            }
        }
        entries.extend(
            scan(repository, &mut similar)?
                .into_iter()
                .map(|item| item.entry),
        );
        Ok(entries)
    }

    fn pair_staged_moves(&self, scanned: &mut [ScannedEntry], sources: &mut HashSet<usize>) {
        let mut deleted = HashMap::<Oid, VecDeque<usize>>::new();
        for (index, item) in scanned.iter().enumerate() {
            if item.regular && item.entry.status == Status::INDEX_DELETED {
                deleted
                    .entry(item.head_to_index.0)
                    .or_default()
                    .push_back(index);
            }
        }
        if deleted.is_empty() {
            return;
        }
        for index in 0..scanned.len() {
            let item = &scanned[index];
            if item.regular && item.entry.status == Status::INDEX_NEW {
                if let Some(source) = deleted
                    .get_mut(&item.head_to_index.1)
                    .and_then(VecDeque::pop_front)
                {
                    mark_moved(scanned, source, index, Status::INDEX_RENAMED);
                    sources.insert(source);
                }
            }
        }
    }

    fn deleted_file_stats(
        &self,
        scanned: &[ScannedEntry],
    ) -> Result<HashMap<FileStat, Vec<usize>>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut stats = HashMap::<FileStat, Vec<usize>>::new();
        for (position, item) in scanned.iter().enumerate() {
            if !item.regular || item.entry.status != Status::WT_DELETED {
                continue;
            }
            let Ok(path) = item.entry.path.as_deref() else {
                continue;
            };
            let stat = index
                .get_path(Path::new(path), 0)
                .filter(|entry| {
                    entry.id == item.deleted_blob && matches!(entry.mode, 0o100644 | 0o100755)
                })
                .and_then(|entry| {
                    FileStat::new(
                        path,
                        entry.file_size,
                        (entry.mtime.seconds(), entry.mtime.nanoseconds()),
                        (entry.ctime.seconds(), entry.ctime.nanoseconds()),
                    )
                });
            if let Some(stat) = stat {
                stats.entry(stat).or_default().push(position);
            }
        }
        Ok(stats)
    }

    fn pair_worktree_moves(
        &self,
        scanned: &mut [ScannedEntry],
        sources: &mut HashSet<usize>,
    ) -> Result<Vec<NewFile>, GitRepositoryError> {
        let Some(root) = self.info.worktree.as_deref() else {
            return Ok(Vec::new());
        };
        let has = |scanned: &[ScannedEntry], status: Status| {
            scanned
                .iter()
                .any(|item| item.regular && item.entry.status == status)
        };
        if !has(scanned, Status::WT_DELETED) || !has(scanned, Status::WT_NEW) {
            return Ok(Vec::new());
        }
        let mut stats = self.deleted_file_stats(scanned)?;
        let added = scanned
            .iter()
            .enumerate()
            .filter(|(_, item)| item.regular && item.entry.status == Status::WT_NEW)
            .filter_map(|(index, item)| Some((index, item.entry.path.as_ref().ok()?.clone())))
            .collect::<Vec<_>>();
        let added_stats =
            crate::parallel::map_ordered(&added, |(_, path)| FileStat::of_file(root, path));
        let mut unread = Vec::new();
        for (item, stat) in added.into_iter().zip(added_stats) {
            // Two deleted files with the same stat data are paired by content.
            let source = stat
                .and_then(|stat| stats.remove(&stat))
                .filter(|sources| sources.len() == 1)
                .map(|sources| sources[0]);
            let Some(source) = source else {
                unread.push(item);
                continue;
            };
            mark_moved(scanned, source, item.0, Status::WT_RENAMED);
            sources.insert(source);
        }
        if unread.is_empty() {
            return Ok(Vec::new());
        }

        let mut steps = crate::perf::Steps::start("status:read-new-files");
        let mut deleted = HashMap::<Oid, VecDeque<usize>>::new();
        for (index, item) in scanned.iter().enumerate() {
            if item.regular
                && item.entry.status == Status::WT_DELETED
                && !item.deleted_blob.is_zero()
                && !sources.contains(&index)
            {
                deleted
                    .entry(item.deleted_blob)
                    .or_default()
                    .push_back(index);
            }
        }
        if deleted.is_empty() {
            return Ok(Vec::new());
        }
        let mut added = crate::parallel::map_ordered(&unread, |(index, path)| {
            NewFile::read(root, *index, path)
        })
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        crate::perf::event("status:new-files-read", added.len());
        crate::perf::event(
            "status:new-bytes-read",
            total_bytes(added.iter().map(|file| file.size)),
        );
        steps.next("status:pair-by-content");
        let mut clean = trees_and_blobs::WorktreeCleanSession::new_read_only(self);
        for file in &added {
            let path = &file.path;
            let has_source = |id: &Oid| deleted.get(id).is_some_and(|indexes| !indexes.is_empty());
            let id = match (file.exact.filter(has_source), file.unix_lines) {
                (Some(id), _) => id,
                // INVARIANT: A file with changed line endings is an unedited move only when Git
                // converts the line endings of that path.
                (None, Some(id)) if has_source(&id) => {
                    let cleaned = std::fs::read(root.join(path)).ok().and_then(|bytes| {
                        let bytes = clean.clean_worktree_form(Path::new(path), &bytes).ok()?;
                        Oid::hash_object(git2::ObjectType::Blob, &bytes).ok()
                    });
                    if cleaned != Some(id) {
                        continue;
                    }
                    id
                }
                _ => continue,
            };
            if let Some(source) = deleted.get_mut(&id).and_then(VecDeque::pop_front) {
                mark_moved(scanned, source, file.index, Status::WT_RENAMED);
                sources.insert(source);
            }
        }
        clean.finish()?;
        added.retain(|file| scanned[file.index].entry.status == Status::WT_NEW);
        Ok(added)
    }

    /// Pairs new files with deleted files that have similar content.
    ///
    /// Returns false, and pairs nothing, when a file also has a staged change or a type change.
    /// libgit2 then compares all files, because one file can be in two comparisons.
    fn pair_edited_worktree_moves(
        &self,
        scanned: &mut [ScannedEntry],
        sources: &mut HashSet<usize>,
        new_files: Vec<NewFile>,
    ) -> Result<bool, GitRepositoryError> {
        let worktree = Status::WT_NEW | Status::WT_DELETED | Status::WT_TYPECHANGE;
        let mut deleted = Vec::new();
        for (index, item) in scanned.iter().enumerate() {
            if !item.regular || !item.entry.status.intersects(worktree) || sources.contains(&index)
            {
                continue;
            }
            match (item.entry.status, item.entry.path.as_ref()) {
                (Status::WT_NEW, Ok(_)) => {}
                (Status::WT_DELETED, _) => deleted.push(index),
                _ => return Ok(false),
            }
        }
        if new_files.is_empty() || deleted.is_empty() {
            return Ok(true);
        }

        let sources_to_compare = deleted
            .iter()
            .map(|index| Deleted {
                path: &scanned[*index].raw_path,
                blob: scanned[*index].deleted_blob,
                is_link: false,
            })
            .collect::<Vec<_>>();
        let targets = new_files
            .iter()
            .map(|file| Added {
                path: file.path.as_bytes(),
                size: file.size,
                is_link: false,
                signature: &file.signature,
            })
            .collect::<Vec<_>>();
        let pairs = self.pair_similar_files(&sources_to_compare, &targets)?;

        crate::perf::event("status:edited-moves", pairs.len());
        let _step = crate::perf::span("status:check-moved-edits");
        let checks = pairs
            .iter()
            .map(|(source, target)| (&new_files[*target], scanned[deleted[*source]].deleted_blob))
            .collect::<Vec<_>>();
        let unedited = self.map_in_workers(&checks, are_unedited)?;
        for ((source, target), unedited) in pairs.into_iter().zip(unedited) {
            let source = deleted[source];
            sources.insert(source);
            let status = if unedited {
                Status::WT_RENAMED
            } else {
                Status::WT_RENAMED | Status::WT_MODIFIED
            };
            mark_moved(scanned, source, new_files[target].index, status);
        }
        Ok(true)
    }
}

fn index_equals_head(
    repository: &git2::Repository,
    reload: bool,
) -> Result<bool, GitRepositoryError> {
    let index_error = |error| GitRepositoryError::Index(error_details(error));
    let mut index = repository.index().map_err(index_error)?;
    if reload {
        index.read(false).map_err(index_error)?;
    }
    crate::perf::event("status:tracked-files", index.len());
    let Ok(head) = repository.head().and_then(|head| head.peel_to_tree()) else {
        return Ok(false);
    };
    trees_and_blobs::index_matches_tree_exact(repository, &head, &index)
}

/// WHY: A filter can change the content, so a file with different bytes can be an unedited move.
fn are_unedited(
    repository: &GitRepository,
    files: &[(&NewFile, Oid)],
) -> Result<Vec<bool>, GitRepositoryError> {
    let Some(root) = repository.info.worktree.as_deref() else {
        return Ok(vec![false; files.len()]);
    };
    let mut clean = trees_and_blobs::WorktreeCleanSession::new_read_only(repository);
    let unedited = files
        .iter()
        .map(|(file, id)| {
            let path = &file.path;
            let is_equal = file.exact == Some(*id) || file.unix_lines == Some(*id);
            if !is_equal && clean.only_line_endings(Path::new(path)).unwrap_or(false) {
                return false;
            }
            let cleaned = std::fs::read(root.join(path)).ok().and_then(|bytes| {
                let bytes = clean.clean_worktree_form(Path::new(path), &bytes).ok()?;
                Oid::hash_object(git2::ObjectType::Blob, &bytes).ok()
            });
            cleaned == Some(*id)
        })
        .collect();
    clean.finish()?;
    Ok(unedited)
}

/// The data that a rename keeps.
///
/// WHY: Git trusts the same size and time for a tracked file. A match needs no read of the file or
/// of the deleted blob.
#[derive(Eq, Hash, PartialEq)]
struct FileStat {
    name: String,
    size: u32,
    modified: (i32, u32),
    /// Only Windows keeps this time in a rename. Other systems use zero.
    created: (i32, u32),
}

impl FileStat {
    /// Returns nothing for a time in whole seconds. Archive tools give many files the same time.
    fn new(path: &str, size: u32, modified: (i32, u32), created: (i32, u32)) -> Option<Self> {
        (modified.1 != 0 && size != 0).then(|| Self {
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            size,
            modified,
            created: if cfg!(windows) { created } else { (0, 0) },
        })
    }

    fn of_file(root: &Path, path: &str) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(root.join(path)).ok()?;
        if !metadata.is_file() {
            return None;
        }
        let index_time = |time: std::io::Result<std::time::SystemTime>| {
            let time = time.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some((i32::try_from(time.as_secs()).ok()?, time.subsec_nanos()))
        };
        Self::new(
            path,
            u32::try_from(metadata.len()).ok()?,
            index_time(metadata.modified())?,
            index_time(metadata.created()).unwrap_or_default(),
        )
    }
}

fn mark_moved(scanned: &mut [ScannedEntry], source: usize, target: usize, status: Status) {
    scanned[target].entry.moved_from = scanned[source].entry.path.as_ref().ok().cloned();
    scanned[target].entry.status = status;
}

impl NewFile {
    fn read(root: &Path, index: usize, path: &str) -> Option<Self> {
        let full_path = root.join(path);
        if !std::fs::symlink_metadata(&full_path).ok()?.is_file() {
            return None;
        }
        let bytes = std::fs::read(full_path).ok()?;
        let hash = |bytes: &[u8]| Oid::hash_object(git2::ObjectType::Blob, bytes).ok();
        let crlf = bytes.windows(2).filter(|pair| pair == b"\r\n").count();
        Some(Self {
            index,
            path: path.to_owned(),
            size: bytes.len() as u64,
            exact: hash(&bytes),
            unix_lines: (crlf > 0)
                .then(|| hash(&trees_and_blobs::strip_crlf(&bytes)))
                .flatten(),
            signature: Signature::new(&bytes),
        })
    }
}

fn scan(
    repository: &git2::Repository,
    options: &mut StatusOptions,
) -> Result<Vec<ScannedEntry>, GitRepositoryError> {
    let statuses = repository
        .statuses(Some(options))
        .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
    let is_file = |mode: git2::FileMode| {
        matches!(
            mode,
            git2::FileMode::Blob | git2::FileMode::BlobExecutable | git2::FileMode::Link
        )
    };
    let mut scanned = Vec::with_capacity(statuses.len());
    for entry in statuses.iter() {
        let status = entry.status();
        let staged = entry.head_to_index();
        let worktree = entry.index_to_workdir();
        let moved = if status.contains(Status::WT_RENAMED) {
            worktree.as_ref()
        } else if status.contains(Status::INDEX_RENAMED) {
            staged.as_ref()
        } else {
            None
        };
        let text = |file: git2::DiffFile<'_>| file.path().and_then(Path::to_str).map(str::to_owned);
        let path = match moved {
            Some(delta) => text(delta.new_file())
                .ok_or_else(|| "Git rename destination is missing or is not UTF-8".to_owned()),
            None => entry
                .path()
                .map(str::to_owned)
                .map_err(|error| error.to_string()),
        };
        let regular = moved.is_none()
            && !entry.path_bytes().ends_with(b"/")
            && [staged.as_ref(), worktree.as_ref()]
                .into_iter()
                .flatten()
                .all(|delta| is_file(delta.old_file().mode()) || is_file(delta.new_file().mode()));
        scanned.push(ScannedEntry {
            raw_path: entry.path_bytes().to_vec(),
            head_to_index: staged
                .as_ref()
                .map_or((Oid::ZERO_SHA1, Oid::ZERO_SHA1), |delta| {
                    (delta.old_file().id(), delta.new_file().id())
                }),
            deleted_blob: worktree
                .as_ref()
                .map_or(Oid::ZERO_SHA1, |delta| delta.old_file().id()),
            regular,
            entry: RenameStatusEntry {
                path,
                status,
                moved_from: moved.and_then(|delta| text(delta.old_file())),
            },
        });
    }
    Ok(scanned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use std::fs;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(files: &[(String, String)], autocrlf: bool) -> Self {
            let root = std::env::temp_dir().join(format!("soda-moves-{}", uuid::Uuid::new_v4()));
            let repository = Repository::init(&root).required("init repository");
            repository
                .config()
                .and_then(|mut config| config.set_bool("core.autocrlf", autocrlf))
                .required("set line endings");
            let fixture = Self(root);
            for (path, text) in files {
                fixture.write(path, text);
            }
            let mut index = repository.index().required("open index");
            index
                .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
                .and_then(|()| index.write())
                .required("stage files");
            let tree = index.write_tree().required("write tree");
            let tree = repository.find_tree(tree).required("find tree");
            let author = git2::Signature::now("Test", "test@example.invalid").required("author");
            repository
                .commit(Some("HEAD"), &author, &author, "base", &tree, &[])
                .required("commit files");
            fixture
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().required("parent")).required("create parent");
            fs::write(path, text).required("write file");
        }

        fn rename(&self, from: &str, to: &str) {
            let to = self.0.join(to);
            fs::create_dir_all(to.parent().required("parent")).required("create parent");
            fs::rename(self.0.join(from), to).required("rename");
        }

        fn status(&self) -> Vec<(String, Status, Option<String>)> {
            let mut entries = GitRepository::discover(&self.0)
                .required("open repository")
                .rename_status_entries(None)
                .required("read status")
                .into_iter()
                .map(|entry| (entry.path.required("path"), entry.status, entry.moved_from))
                .collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            entries
        }

        /// The result when libgit2 compares every pair of files.
        fn native_status(&self) -> Vec<(String, Status, Option<String>)> {
            let repository = Repository::open(&self.0).required("open repository");
            let mut options = StatusOptions::new();
            options
                .include_untracked(true)
                .recurse_untracked_dirs(true)
                .renames_head_to_index(true)
                .renames_index_to_workdir(true);
            let mut entries = scan(&repository, &mut options)
                .required("read status")
                .into_iter()
                .map(|item| {
                    let entry = item.entry;
                    (entry.path.required("path"), entry.status, entry.moved_from)
                })
                .collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            entries
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn body(seed: usize) -> String {
        (0..12)
            .map(|line| {
                format!(
                    "file {seed} line {line} {}\n",
                    (seed * 7919 + line * 31) % 9973
                )
            })
            .collect()
    }

    #[test]
    fn every_file_of_a_large_move_is_paired() {
        // libgit2 compares at most 1,000 sources, so this count must be larger.
        let files = (0..1_010)
            .map(|index| (format!("old/f{index:04}.txt"), body(index)))
            .collect::<Vec<_>>();
        let fixture = Fixture::new(&files, false);
        fixture.rename("old", "new");
        let expected = files
            .iter()
            .map(|(path, _)| {
                (
                    path.replacen("old/", "new/", 1),
                    Status::WT_RENAMED,
                    Some(path.clone()),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(fixture.status(), expected);
    }

    #[test]
    fn a_move_with_the_same_stat_data_is_paired_without_a_read() {
        let files = [
            ("old/a.txt".to_owned(), body(1)),
            ("old/b.txt".to_owned(), body(2)),
        ];
        let fixture = Fixture::new(&files, false);
        fixture.rename("old", "new");
        let repository = GitRepository::discover(&fixture.0).required("open repository");
        let stat = FileStat::of_file(&fixture.0, "new/a.txt").required("stat data");
        let mut options = StatusOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true);
        let scanned = scan(&repository._repository, &mut options).required("scan");
        let stats = repository.deleted_file_stats(&scanned).required("stats");
        let source = stats.get(&stat).required("a source with equal stat data")[0];
        assert_eq!(scanned[source].entry.path.as_deref(), Ok("old/a.txt"));

        // An edit changes the time, so the content decides.
        fixture.write("new/b.txt", &body(2).replace("line", "LINE"));
        let edited = FileStat::of_file(&fixture.0, "new/b.txt").required("stat data");
        assert!(!stats.contains_key(&edited));
    }

    #[test]
    fn small_trees_give_the_same_result_as_libgit2() {
        let mut files = (0..8)
            .map(|index| (format!("old/f{index}.txt"), body(index)))
            .collect::<Vec<_>>();
        files.push(("old/same-a.txt".to_owned(), body(50)));
        files.push(("old/same-b.txt".to_owned(), body(50)));
        files.push(("old/short.txt".to_owned(), "x\n".to_owned()));
        files.push(("old/empty.txt".to_owned(), String::new()));
        files.push(("edited.txt".to_owned(), body(60)));
        files.push(("gone.txt".to_owned(), body(61)));
        for autocrlf in [false, true] {
            let fixture = Fixture::new(&files, autocrlf);
            fixture.rename("old", "new/deep");
            // f0 is moved and edited. f1 is moved with new line endings. f2 is replaced.
            fixture.write("new/deep/f0.txt", &format!("{}one more line\n", body(0)));
            fixture.write("new/deep/f1.txt", &body(1).replace('\n', "\r\n"));
            fixture.write("new/deep/f2.txt", "nothing in common\n");
            fixture.write("edited.txt", &format!("{}edit\n", body(60)));
            fs::remove_file(fixture.0.join("gone.txt")).required("delete file");
            assert_eq!(
                fixture.status(),
                fixture.native_status(),
                "autocrlf={autocrlf}"
            );
        }
    }

    #[test]
    fn an_edited_move_is_paired_after_the_first_thousand_deleted_files() {
        let mut files = (0..1_010)
            .map(|index| (format!("gone/f{index:04}.txt"), body(index)))
            .collect::<Vec<_>>();
        files.push(("old/last.txt".to_owned(), body(5_000)));
        let fixture = Fixture::new(&files, false);
        fixture.rename("old", "new");
        fixture.write("new/last.txt", &format!("{}one more line\n", body(5_000)));
        fs::remove_dir_all(fixture.0.join("gone")).required("delete files");
        let status = fixture.status();
        assert_eq!(
            status.iter().find(|entry| entry.0 == "new/last.txt"),
            Some(&(
                "new/last.txt".to_owned(),
                Status::WT_RENAMED | Status::WT_MODIFIED,
                Some("old/last.txt".to_owned())
            ))
        );
        assert_eq!(status.len(), 1_011);
    }

    #[test]
    fn files_from_one_template_are_paired_with_their_own_source() {
        let note = |index: usize| {
            let shared = (0..10)
                .map(|line| format!("shared heading {line}\n"))
                .collect::<String>();
            shared + &body(index)
        };
        let files = (0..200)
            .map(|index| (format!("old/f{index:03}.txt"), note(index)))
            .collect::<Vec<_>>();
        let fixture = Fixture::new(&files, false);
        fs::remove_dir_all(fixture.0.join("old")).required("delete files");
        // The new names are in the opposite order, so the names cannot help.
        for index in 0..150 {
            fixture.write(
                &format!("new/g{:03}.txt", 149 - index),
                &format!("{}edit\n", note(index)),
            );
        }
        fixture.write("new/other.txt", "nothing in common\n");
        let status = fixture.status();
        for index in 0..150 {
            assert!(
                status.contains(&(
                    format!("new/g{:03}.txt", 149 - index),
                    Status::WT_RENAMED | Status::WT_MODIFIED,
                    Some(format!("old/f{index:03}.txt"))
                )),
                "{index}"
            );
        }
        // libgit2 is not the reference here. It pairs some of these files with a wrong source.
        assert_eq!(status.len(), 201);
    }

    impl Fixture {
        fn commit(&self) -> Oid {
            let repository = Repository::open(&self.0).required("open repository");
            let mut index = repository.index().required("open index");
            index
                .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
                .and_then(|()| index.update_all(["*"], None))
                .and_then(|()| index.write())
                .required("stage files");
            let tree = index.write_tree().required("write tree");
            let tree = repository.find_tree(tree).required("find tree");
            let author = git2::Signature::now("Test", "test@example.invalid").required("author");
            let parent = repository
                .head()
                .and_then(|head| head.peel_to_commit())
                .required("parent");
            repository
                .commit(Some("HEAD"), &author, &author, "next", &tree, &[&parent])
                .required("commit files")
        }

        fn name_status(&self, commit: Oid) -> String {
            let repository = GitRepository::discover(&self.0).required("open repository");
            let text = repository.commit_name_status(commit).required("compare");
            String::from_utf8(text).required("text")
        }

        fn native_name_status(&self, commit: Oid) -> String {
            let repository = Repository::open(&self.0).required("open repository");
            let commit = repository.find_commit(commit).required("commit");
            let old = commit
                .parent(0)
                .and_then(|parent| parent.tree())
                .required("old tree");
            let new = commit.tree().required("new tree");
            let mut diff = repository
                .diff_tree_to_tree(Some(&old), Some(&new), None)
                .required("compare");
            diff.find_similar(None).required("find moves");
            let mut text = Vec::new();
            diff.print(git2::DiffFormat::NameStatus, |_, _, line| {
                text.extend_from_slice(line.content());
                true
            })
            .required("print");
            String::from_utf8(text).required("text")
        }
    }

    #[test]
    fn a_small_commit_has_the_same_name_status_as_libgit2() {
        let mut files = (0..8)
            .map(|index| (format!("old/f{index}.txt"), body(index)))
            .collect::<Vec<_>>();
        files.push(("old/same-a.txt".to_owned(), body(50)));
        files.push(("old/same-b.txt".to_owned(), body(50)));
        files.push(("old/empty.txt".to_owned(), String::new()));
        files.push(("edited.txt".to_owned(), body(60)));
        files.push(("gone.txt".to_owned(), body(61)));
        let fixture = Fixture::new(&files, false);
        fixture.rename("old", "new/deep");
        fixture.write("new/deep/f0.txt", &format!("{}one more line\n", body(0)));
        fixture.write("new/deep/f2.txt", "nothing in common\n");
        fixture.write("edited.txt", &format!("{}edit\n", body(60)));
        fs::remove_file(fixture.0.join("gone.txt")).required("delete file");
        let moved = fixture.commit();
        let text = fixture.name_status(moved);
        assert_eq!(text, fixture.native_name_status(moved));
        assert!(text.contains("R\told/f0.txt  new/deep/f0.txt \n"), "{text}");

        // Only new files, and a change of the file mode.
        fixture.write("later.txt", &body(70));
        let repository = Repository::open(&fixture.0).required("open repository");
        let mut index = repository.index().required("open index");
        let mut entry = index
            .get_path(Path::new("edited.txt"), 0)
            .required("index entry");
        entry.mode = 0o100_755;
        index
            .add(&entry)
            .and_then(|()| index.write())
            .required("set mode");
        let tree = index.write_tree().required("write tree");
        let tree = repository.find_tree(tree).required("find tree");
        let author = git2::Signature::now("Test", "test@example.invalid").required("author");
        let parent = repository.find_commit(moved).required("parent");
        let mode = repository
            .commit(Some("HEAD"), &author, &author, "mode", &tree, &[&parent])
            .required("commit mode");
        let added = fixture.commit();
        for commit in [mode, added] {
            assert_eq!(
                fixture.name_status(commit),
                fixture.native_name_status(commit)
            );
        }
        assert!(!fixture.name_status(mode).is_empty());

        for rule in ["false", "copies"] {
            repository
                .config()
                .and_then(|mut config| config.set_str("diff.renames", rule))
                .required("set rule");
            assert_eq!(
                fixture.name_status(moved),
                fixture.native_name_status(moved),
                "{rule}"
            );
        }
    }

    #[test]
    fn a_commit_that_moves_many_similar_files_pairs_each_one() {
        // libgit2 compares at most 1,000 deleted files, so this count must be larger.
        let note = |index: usize| "shared heading\n".repeat(3) + &body(index);
        let files = (0..1_100)
            .map(|index| (format!("old/f{index:04}.txt"), note(index)))
            .collect::<Vec<_>>();
        let fixture = Fixture::new(&files, false);
        fixture.rename("old", "new");
        for index in 1_050..1_100 {
            fixture.write(
                &format!("new/f{index:04}.txt"),
                &format!("{}edit\n", note(index)),
            );
        }
        let commit = fixture.commit();
        let expected = (0..1_100)
            .map(|index| format!("R\told/f{index:04}.txt  new/f{index:04}.txt \n"))
            .collect::<String>();
        assert_eq!(fixture.name_status(commit), expected);

        let repository = GitRepository::discover(&fixture.0).required("open repository");
        let base = repository.commit_parents(commit).required("parents")[0];
        let outgoing = repository
            .list_outgoing_commits_full_history(Some(base), commit)
            .required("outgoing");
        assert_eq!(outgoing[0].files.len(), 1_100);
        assert!(outgoing[0]
            .files
            .iter()
            .all(|file| file.old_path == Some(file.path.replacen("new/", "old/", 1))));
        // The history of a moved file continues at its old path.
        let path = "new/f1099.txt".to_owned();
        for range in [None, Some(1..3)] {
            let history = repository
                .file_history(&path, 10, None, range.clone())
                .required("history");
            let expected = if range.is_some() { 1 } else { 2 };
            assert_eq!(history.len(), expected, "{range:?}");
        }
    }

    #[test]
    fn worker_threads_normalize_edited_files_like_one_thread() {
        // This count uses more than one worker.
        let paths = (0..200)
            .map(|index| format!("notes/f{index:03}.txt"))
            .collect::<Vec<_>>();
        let mut files = paths
            .iter()
            .enumerate()
            .map(|(index, path)| (path.clone(), body(index)))
            .collect::<Vec<_>>();
        files.push((".gitattributes".to_owned(), "* text=auto\n".to_owned()));
        let fixture = Fixture::new(&files, true);
        for (index, path) in paths.iter().enumerate() {
            let edit = if index % 2 == 0 { "edit\n" } else { "" };
            let text = format!("{}{edit}", body(index)).replace('\n', "\r\n");
            fixture.write(path, &text);
        }
        let repository = GitRepository::discover(&fixture.0).required("open repository");
        let mut workers = repository.worktree_status_normalizer();
        workers.prepare_edited(&paths).required("prepare");
        let mut serial = repository.worktree_status_normalizer();
        for (index, path) in paths.iter().enumerate() {
            let expected = if index % 2 == 0 {
                Status::WT_MODIFIED
            } else {
                Status::CURRENT
            };
            for normalizer in [&mut workers, &mut serial] {
                let status = normalizer
                    .normalize(Path::new(path), Status::WT_MODIFIED)
                    .required("normalize");
                assert_eq!(status, expected, "{path}");
            }
        }
    }

    #[test]
    fn the_quick_edit_check_is_used_only_when_no_filter_can_apply() {
        let files = [("notes/a.txt".to_owned(), body(1))];
        for (attributes, expected) in [
            ("* text=auto\n*.png binary\n*.sh text eol=lf\n", true),
            ("*.md diff=markdown\n", true),
            ("*.bin filter=lfs\n", false),
            ("*.txt working-tree-encoding=UTF-16\n", false),
            ("*.txt ident\n", false),
            ("[attr]mine text\n", false),
            ("*.txt eol=wrong\n", false),
            ("*.txt text=wrong\n", false),
        ] {
            let fixture = Fixture::new(&files, true);
            // A rule in a parent folder and a rule in the folder of the file must both count.
            for folder in ["", "notes/"] {
                let path = format!("{folder}.gitattributes");
                fixture.write(&path, attributes);
                let repository = GitRepository::discover(&fixture.0).required("open repository");
                let mut clean = trees_and_blobs::WorktreeCleanSession::new_read_only(&repository);
                let quick = clean
                    .only_line_endings(Path::new("notes/a.txt"))
                    .required("check attributes");
                assert_eq!(quick, expected, "{folder} {attributes}");
                fs::remove_file(fixture.0.join(path)).required("delete attributes");
            }
        }
    }

    #[test]
    fn staged_moves_give_the_same_result_as_libgit2() {
        let files = (0..4)
            .map(|index| (format!("old/f{index}.txt"), body(index)))
            .collect::<Vec<_>>();
        let fixture = Fixture::new(&files, false);
        fixture.rename("old", "new");
        let repository = Repository::open(&fixture.0).required("open repository");
        let mut index = repository.index().required("open index");
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .and_then(|()| index.update_all(["*"], None))
            .and_then(|()| index.write())
            .required("stage the move");
        fixture.write("new/f3.txt", &format!("{}later edit\n", body(3)));
        let status = fixture.status();
        assert_eq!(status, fixture.native_status());
        assert_eq!(
            status[0],
            (
                "new/f0.txt".to_owned(),
                Status::INDEX_RENAMED,
                Some("old/f0.txt".to_owned())
            )
        );
    }
}
