//! Worktree status with moves paired by content.
//!
//! WHY: libgit2 compares each new file with up to 1,000 deleted files. That is slow for a large
//! move, and it reports the files after the first 1,000 as separate adds and deletes. Files with
//! equal content are paired here by hash. Moved and edited files are paired here by similarity.
//! libgit2 compares only staged files and files whose type changed.

mod similarity;

use self::similarity::{sizes_are_near, Signature};
use super::*;
use git2::{Status, StatusOptions};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};

/// The lowest similarity of a move, as in Git.
const MIN_SCORE: u8 = 50;
/// The lowest similarity for a pair with the same unique file name. Git also uses 75.
const MIN_SAME_NAME_SCORE: u8 = 75;
/// The number of deleted files that are compared with every new file, as in Git and libgit2.
/// Measured in a release build with 792 new files: 0.1 s for small notes, and 0.27 s for deleted
/// files with an average size of 54 KB. Most of that time reads the deleted files.
const MAX_COMPARED_SOURCES: usize = 1_000;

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

/// The blob IDs that a worktree file can have in the repository.
struct ContentIds {
    exact: Option<Oid>,
    /// The ID after CRLF becomes LF, for a file that contains CRLF.
    unix_lines: Option<Oid>,
}

impl GitRepository {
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
        let mut plain = options();
        if let Some(specs) = pathspecs {
            plain.disable_pathspec_match(true);
            for spec in specs {
                plain.pathspec(spec);
            }
        }
        let mut scanned = scan(repository, &mut plain)?;

        let mut phases = crate::perf::Steps::start("status:pair-moves");
        let mut sources = HashSet::new();
        self.pair_staged_moves(&mut scanned, &mut sources);
        self.pair_worktree_moves(&mut scanned, &mut sources)?;
        phases.next("status:compare-edited-moves");
        let compared = self.pair_edited_worktree_moves(&mut scanned, &mut sources)?;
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
    ) -> Result<(), GitRepositoryError> {
        let Some(root) = self.info.worktree.as_deref() else {
            return Ok(());
        };
        let has = |scanned: &[ScannedEntry], status: Status| {
            scanned
                .iter()
                .any(|item| item.regular && item.entry.status == status)
        };
        if !has(scanned, Status::WT_DELETED) || !has(scanned, Status::WT_NEW) {
            return Ok(());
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
        let added = unread;
        if added.is_empty() {
            return Ok(());
        }

        let _sample = crate::perf::sample("status:pair-by-content");
        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut deleted = HashMap::<Oid, VecDeque<usize>>::new();
        let mut sizes = BTreeSet::new();
        for (index, item) in scanned.iter().enumerate() {
            if !item.regular || item.entry.status != Status::WT_DELETED || sources.contains(&index)
            {
                continue;
            }
            if let Ok((size, git2::ObjectType::Blob)) = odb.read_header(item.deleted_blob) {
                sizes.insert(size as u64);
                deleted
                    .entry(item.deleted_blob)
                    .or_default()
                    .push_back(index);
            }
        }
        if deleted.is_empty() {
            return Ok(());
        }
        let contents =
            crate::parallel::map_ordered(&added, |(_, path)| content_ids(&root.join(path), &sizes));
        let mut clean = trees_and_blobs::WorktreeCleanSession::new_read_only(self);
        for ((index, path), ids) in added.iter().zip(contents) {
            let has_source = |id: &Oid| deleted.get(id).is_some_and(|indexes| !indexes.is_empty());
            let id = match (ids.exact.filter(has_source), ids.unix_lines) {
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
                mark_moved(scanned, source, *index, Status::WT_RENAMED);
                sources.insert(source);
            }
        }
        clean.finish()
    }

    /// Pairs new files with deleted files that have similar content.
    ///
    /// Returns false, and pairs nothing, when a file also has a staged change or a type change.
    /// libgit2 then compares all files, because one file can be in two comparisons.
    fn pair_edited_worktree_moves(
        &self,
        scanned: &mut [ScannedEntry],
        sources: &mut HashSet<usize>,
    ) -> Result<bool, GitRepositoryError> {
        let Some(root) = self.info.worktree.as_deref() else {
            return Ok(false);
        };
        let worktree = Status::WT_NEW | Status::WT_DELETED | Status::WT_TYPECHANGE;
        let mut added = Vec::new();
        let mut deleted = Vec::new();
        for (index, item) in scanned.iter().enumerate() {
            if !item.regular || !item.entry.status.intersects(worktree) || sources.contains(&index)
            {
                continue;
            }
            match (item.entry.status, item.entry.path.as_ref()) {
                (Status::WT_NEW, Ok(path)) => added.push((index, path.clone())),
                (Status::WT_DELETED, _) => deleted.push(index),
                _ => return Ok(false),
            }
        }
        if added.is_empty() || deleted.is_empty() {
            return Ok(true);
        }
        let mut targets = crate::parallel::map_ordered(&added, |(index, path)| {
            let path = root.join(path);
            let regular = std::fs::symlink_metadata(&path).is_ok_and(|data| data.is_file());
            let bytes = regular.then(|| std::fs::read(&path).ok()).flatten()?;
            Some((*index, bytes.len() as u64, Signature::new(&bytes)))
        })
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let read_source = |id: Oid, is_near: &dyn Fn(u64) -> bool| {
            let (size, kind) = odb.read_header(id).ok()?;
            if kind != git2::ObjectType::Blob || !is_near(size as u64) {
                return None;
            }
            let blob = odb.read(id).ok()?;
            Some((size as u64, Signature::new(blob.data())))
        };

        let mut by_name = HashMap::<&[u8], Option<usize>>::new();
        for index in &deleted {
            by_name
                .entry(file_name(&scanned[*index].raw_path))
                .and_modify(|source| *source = None)
                .or_insert(Some(*index));
        }
        let mut target_names = HashMap::<&[u8], usize>::new();
        for (index, _) in &added {
            *target_names
                .entry(file_name(&scanned[*index].raw_path))
                .or_default() += 1;
        }
        let mut pairs = Vec::new();
        for (index, size, signature) in &targets {
            let name = file_name(&scanned[*index].raw_path);
            let Some(Some(source)) = by_name.get(name).filter(|_| target_names[name] == 1) else {
                continue;
            };
            let near = |other| sizes_are_near(*size, other);
            if read_source(scanned[*source].deleted_blob, &near)
                .is_some_and(|(_, source)| source.score(signature) >= MIN_SAME_NAME_SCORE)
            {
                pairs.push((*source, *index));
            }
        }
        let mut clean = trees_and_blobs::WorktreeCleanSession::new_read_only(self);
        // A filter can change the content, so a pair with different bytes can be an unedited move.
        let mut mark = |scanned: &mut [ScannedEntry], source: usize, target: usize| {
            let cleaned = scanned[target].entry.path.as_ref().ok().and_then(|path| {
                let bytes = std::fs::read(root.join(path)).ok()?;
                let bytes = clean.clean_worktree_form(Path::new(path), &bytes).ok()?;
                Oid::hash_object(git2::ObjectType::Blob, &bytes).ok()
            });
            let status = if cleaned == Some(scanned[source].deleted_blob) {
                Status::WT_RENAMED
            } else {
                Status::WT_RENAMED | Status::WT_MODIFIED
            };
            mark_moved(scanned, source, target, status);
        };
        for (source, target) in pairs {
            mark(scanned, source, target);
            sources.insert(source);
        }
        targets.retain(|(index, ..)| scanned[*index].entry.status == Status::WT_NEW);
        if targets.is_empty() {
            clean.finish()?;
            return Ok(true);
        }

        let candidates = deleted
            .iter()
            .filter(|index| !sources.contains(index))
            .take(MAX_COMPARED_SOURCES)
            .filter_map(|index| {
                let near = |size| targets.iter().any(|target| sizes_are_near(target.1, size));
                let (size, signature) = read_source(scanned[*index].deleted_blob, &near)?;
                Some((*index, size, signature))
            })
            .collect::<Vec<_>>();
        let mut scores = crate::parallel::map_ordered(&targets, |(target, size, signature)| {
            candidates
                .iter()
                .filter(|(_, other, _)| sizes_are_near(*size, *other))
                .map(|(source, _, other)| (Reverse(other.score(signature)), *target, *source))
                .filter(|(Reverse(score), ..)| *score >= MIN_SCORE)
                .collect::<Vec<_>>()
        })
        .concat();
        // The best pair is first. Equal scores keep path order, so the result is repeatable.
        scores.sort_unstable();
        for (_, target, source) in scores {
            if scanned[target].entry.status == Status::WT_NEW && sources.insert(source) {
                mark(scanned, source, target);
            }
        }
        clean.finish()?;
        Ok(true)
    }
}

fn file_name(path: &[u8]) -> &[u8] {
    path.rsplit(|byte| *byte == b'/').next().unwrap_or(path)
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

/// Hashes a file only when a deleted blob can have the same content.
fn content_ids(path: &Path, sizes: &BTreeSet<u64>) -> ContentIds {
    let none = ContentIds {
        exact: None,
        unix_lines: None,
    };
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return none;
    };
    let length = metadata.len();
    // Line-ending conversion removes at most one of each two bytes.
    if !metadata.is_file() || sizes.range(length.div_ceil(2)..=length).next().is_none() {
        return none;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return none;
    };
    let hash = |bytes: &[u8]| Oid::hash_object(git2::ObjectType::Blob, bytes).ok();
    let crlf = bytes.windows(2).filter(|pair| pair == b"\r\n").count();
    ContentIds {
        exact: sizes
            .contains(&(bytes.len() as u64))
            .then(|| hash(&bytes))
            .flatten(),
        unix_lines: (crlf > 0 && sizes.contains(&((bytes.len() - crlf) as u64)))
            .then(|| {
                let mut unix = Vec::with_capacity(bytes.len() - crlf);
                for (index, byte) in bytes.iter().enumerate() {
                    if *byte != b'\r' || bytes.get(index + 1) != Some(&b'\n') {
                        unix.push(*byte);
                    }
                }
                hash(&unix)
            })
            .flatten(),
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
        let files = (0..40)
            .map(|index| (format!("old/f{index:02}.txt"), note(index)))
            .collect::<Vec<_>>();
        let fixture = Fixture::new(&files, false);
        fs::remove_dir_all(fixture.0.join("old")).required("delete files");
        // The new names are in the opposite order, so the names cannot help.
        for index in 0..30 {
            fixture.write(
                &format!("new/g{:02}.txt", 29 - index),
                &format!("{}edit\n", note(index)),
            );
        }
        fixture.write("new/other.txt", "nothing in common\n");
        let status = fixture.status();
        for index in 0..30 {
            assert!(
                status.contains(&(
                    format!("new/g{:02}.txt", 29 - index),
                    Status::WT_RENAMED | Status::WT_MODIFIED,
                    Some(format!("old/f{index:02}.txt"))
                )),
                "{index}"
            );
        }
        // libgit2 is not the reference here. It pairs some of these files with a wrong source.
        assert_eq!(status.len(), 41);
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
