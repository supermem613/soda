//! Moves between two commits.
//!
//! WHY: libgit2 took 17 s to pair the files of one commit that moves 14,000 files, and it stops
//! after 1,000 deleted files.

use super::pairing::{count_read, Added, Deleted};
use crate::git_engine::*;
use git2::Delta;
use std::collections::{HashMap, HashSet, VecDeque};

/// A changed file. A deleted file has the same old and new path, and so has a new file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TreeDelta {
    pub(crate) status: Delta,
    pub(crate) old_path: Vec<u8>,
    pub(crate) new_path: Vec<u8>,
    pub(crate) old_blob: Oid,
    pub(crate) new_blob: Oid,
    pub(crate) old_mode: u32,
    pub(crate) new_mode: u32,
}

const LINK_MODE: u32 = 0o120_000;

fn is_file(mode: u32) -> bool {
    matches!(mode, 0o100_644 | 0o100_755 | LINK_MODE)
}

/// The value of `diff.renames`.
enum RenameRule {
    Off,
    Moves,
    /// Copies need the search of libgit2.
    Copies,
}

fn list(diff: &git2::Diff<'_>) -> Vec<TreeDelta> {
    diff.deltas()
        .map(|delta| {
            let (old, new) = (delta.old_file(), delta.new_file());
            let path = |file: &git2::DiffFile<'_>| file.path_bytes().unwrap_or_default().to_vec();
            TreeDelta {
                status: delta.status(),
                old_path: path(&old),
                new_path: path(&new),
                old_blob: old.id(),
                new_blob: new.id(),
                old_mode: u32::from(old.mode()),
                new_mode: u32::from(new.mode()),
            }
        })
        .collect()
}

impl GitRepository {
    fn rename_rule(&self) -> Result<RenameRule, GitRepositoryError> {
        let config = self
            ._repository
            .config()
            .and_then(|mut config| config.snapshot())
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        Ok(match config.get_string("diff.renames") {
            Ok(rule) if matches!(rule.to_ascii_lowercase().as_str(), "copies" | "copy") => {
                RenameRule::Copies
            }
            Ok(rule) if git2::Config::parse_bool(rule.as_str()).is_ok_and(|on| !on) => {
                RenameRule::Off
            }
            _ => RenameRule::Moves,
        })
    }

    /// Lists the changes of a tree comparison, with moved files as `Renamed`.
    pub(crate) fn tree_deltas_with_moves(
        &self,
        mut diff: git2::Diff<'_>,
    ) -> Result<Vec<TreeDelta>, GitRepositoryError> {
        let mut deltas = list(&diff);
        let mut deleted = Vec::new();
        let mut added = Vec::new();
        for (index, delta) in deltas.iter().enumerate() {
            match delta.status {
                Delta::Deleted if is_file(delta.old_mode) => deleted.push(index),
                Delta::Added if is_file(delta.new_mode) => added.push(index),
                _ => {}
            }
        }
        crate::perf::add("git:changed-files", deltas.len());
        match self.rename_rule()? {
            RenameRule::Off => return Ok(deltas),
            RenameRule::Copies => {
                diff.find_similar(None)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                return Ok(list(&diff));
            }
            RenameRule::Moves if deleted.is_empty() || added.is_empty() => return Ok(deltas),
            RenameRule::Moves => {}
        }
        let _step = crate::perf::sample("git:find-moves");
        let mut pairs = Vec::new();
        let mut by_blob = HashMap::<Oid, VecDeque<usize>>::new();
        for index in &deleted {
            by_blob
                .entry(deltas[*index].old_blob)
                .or_default()
                .push_back(*index);
        }
        added.retain(|target| {
            let source = by_blob
                .get_mut(&deltas[*target].new_blob)
                .and_then(VecDeque::pop_front);
            pairs.extend(source.map(|source| (source, *target)));
            source.is_none()
        });
        crate::perf::add("moves:unedited", pairs.len());
        let used = pairs.iter().map(|pair| pair.0).collect::<HashSet<_>>();
        deleted.retain(|source| !used.contains(source));
        let edited = self.edited_tree_moves(&deltas, &deleted, &added)?;
        crate::perf::add("moves:edited", edited.len());
        pairs.extend(edited);

        let mut gone = HashSet::new();
        for (source, target) in pairs {
            let old = &deltas[source];
            let (old_path, old_blob, old_mode) = (old.old_path.clone(), old.old_blob, old.old_mode);
            let new = &mut deltas[target];
            new.status = Delta::Renamed;
            new.old_path = old_path;
            new.old_blob = old_blob;
            new.old_mode = old_mode;
            gone.insert(source);
        }
        let mut index = 0;
        deltas.retain(|_| {
            index += 1;
            !gone.contains(&(index - 1))
        });
        Ok(deltas)
    }

    fn edited_tree_moves(
        &self,
        deltas: &[TreeDelta],
        deleted: &[usize],
        added: &[usize],
    ) -> Result<Vec<(usize, usize)>, GitRepositoryError> {
        if deleted.is_empty() || added.is_empty() {
            return Ok(Vec::new());
        }
        let step = crate::perf::sample("moves:read-new-files");
        let mut sizes = self.map_in_workers(deleted, |repository, deleted| {
            let odb = repository
                ._repository
                .odb()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            Ok(deleted
                .iter()
                .map(|index| odb.read_header(deltas[*index].old_blob))
                .map(|header| header.map_or(0, |(size, _)| size as u64))
                .collect())
        })?;
        sizes.sort_unstable();
        let wanted = added
            .iter()
            .map(|index| (deltas[*index].new_blob, sizes.as_slice()))
            .collect::<Vec<_>>();
        let read = self.read_near_blobs(&wanted)?;
        count_read(["moves:new-files-read", "moves:new-bytes-read"], &read);
        drop(step);
        let new_files = added
            .iter()
            .zip(&read)
            .filter_map(|(index, read)| Some((*index, read.as_ref()?)))
            .collect::<Vec<_>>();
        let targets = new_files
            .iter()
            .map(|(index, (size, signature))| Added {
                path: &deltas[*index].new_path,
                size: *size,
                is_link: deltas[*index].new_mode == LINK_MODE,
                signature,
            })
            .collect::<Vec<_>>();
        let sources = deleted
            .iter()
            .map(|index| Deleted {
                path: &deltas[*index].old_path,
                blob: deltas[*index].old_blob,
                is_link: deltas[*index].old_mode == LINK_MODE,
            })
            .collect::<Vec<_>>();
        let pairs = self.pair_similar_files(&sources, &targets)?;
        Ok(pairs
            .into_iter()
            .map(|(source, target)| (deleted[source], new_files[target].0))
            .collect())
    }

    /// Compares two trees and returns a libgit2 comparison of the selected files and their moves.
    ///
    /// WHY: Only libgit2 can make a patch. The search for moves needs all files, so the matcher
    /// finds the other path first, and libgit2 then compares only these files.
    pub(crate) fn diff_selected_files(
        &self,
        old_tree: Option<&git2::Tree<'_>>,
        new_tree: &git2::Tree<'_>,
        selected: &HashSet<&str>,
    ) -> Result<git2::Diff<'_>, GitRepositoryError> {
        let is_selected =
            |path: &[u8]| std::str::from_utf8(path).is_ok_and(|path| selected.contains(path));
        let compare = |paths: &[&[u8]]| {
            let mut options = DiffOptions::new();
            options
                .context_lines(0)
                .force_text(true)
                .include_typechange(true)
                .disable_pathspec_match(true);
            for path in paths {
                options.pathspec(*path);
            }
            self._repository
                .diff_tree_to_tree(old_tree, Some(new_tree), Some(&mut options))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        };
        let all = compare(&[])?;
        let is_moved = all.deltas().any(|delta| {
            matches!(delta.status(), Delta::Added | Delta::Deleted)
                && delta.new_file().path_bytes().is_some_and(is_selected)
        });
        if !is_moved {
            return Ok(all);
        }
        let deltas = self.tree_deltas_with_moves(all)?;
        let paths = deltas
            .iter()
            .filter(|delta| is_selected(&delta.old_path) || is_selected(&delta.new_path))
            .flat_map(|delta| [delta.old_path.as_slice(), delta.new_path.as_slice()])
            .collect::<Vec<_>>();
        let mut diff = compare(&paths)?;
        diff.find_similar(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(diff)
    }
}
