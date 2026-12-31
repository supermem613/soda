//! Pairs deleted files with new files that have similar content, in one pass.

use super::similarity::{sizes_are_near, Signature};
use crate::git_engine::*;
use std::cmp::Reverse;
use std::collections::HashMap;

/// The lowest similarity of a move, as in Git.
const MIN_SCORE: u8 = 50;
/// The lowest similarity for a pair with the same unique file name. Git also uses 75.
const MIN_SAME_NAME_SCORE: u8 = 75;
/// The number of deleted files that are compared with every new file, as in Git and libgit2.
/// Measured in a release build with 792 new files: 0.1 s for small notes, and 0.27 s for deleted
/// files with an average size of 54 KB. Most of that time reads the deleted files.
const MAX_COMPARED_SOURCES: usize = 1_000;

pub(super) struct Deleted<'a> {
    pub(super) path: &'a [u8],
    pub(super) blob: Oid,
    /// A symbolic link is never the source of a regular file.
    pub(super) is_link: bool,
}

pub(super) struct Added<'a> {
    pub(super) path: &'a [u8],
    pub(super) size: u64,
    pub(super) is_link: bool,
    pub(super) signature: &'a Signature,
}

fn file_name(path: &[u8]) -> &[u8] {
    path.rsplit(|byte| *byte == b'/').next().unwrap_or(path)
}

impl GitRepository {
    /// Returns pairs of positions in `deleted` and `added`. Each file is in one pair at most.
    pub(super) fn pair_similar_files(
        &self,
        deleted: &[Deleted<'_>],
        added: &[Added<'_>],
    ) -> Result<Vec<(usize, usize)>, GitRepositoryError> {
        if deleted.is_empty() || added.is_empty() {
            return Ok(Vec::new());
        }
        let mut steps = crate::perf::Steps::start("moves:compare-same-names");
        let mut by_name = HashMap::<&[u8], Option<usize>>::new();
        for (source, file) in deleted.iter().enumerate() {
            by_name
                .entry(file_name(file.path))
                .and_modify(|source| *source = None)
                .or_insert(Some(source));
        }
        let mut new_names = HashMap::<&[u8], usize>::new();
        for file in added {
            *new_names.entry(file_name(file.path)).or_default() += 1;
        }
        let same_names = added
            .iter()
            .enumerate()
            .filter(|(_, file)| new_names[file_name(file.path)] == 1)
            .filter_map(|(target, file)| {
                let source = by_name.get(file_name(file.path)).copied()??;
                (deleted[source].is_link == file.is_link).then_some((source, target))
            })
            .collect::<Vec<_>>();
        let wanted = same_names
            .iter()
            .map(|(source, target)| {
                let sizes = std::slice::from_ref(&added[*target].size);
                (deleted[*source].blob, sizes)
            })
            .collect::<Vec<_>>();
        let read = self.read_near_blobs(&wanted)?;
        count_read(
            ["moves:deleted-files-read", "moves:deleted-bytes-read"],
            &read,
        );
        let mut pairs = Vec::new();
        let mut sources = vec![false; deleted.len()];
        let mut targets = vec![false; added.len()];
        for ((source, target), read) in same_names.into_iter().zip(read) {
            let is_move = read
                .is_some_and(|(_, old)| old.score(added[target].signature) >= MIN_SAME_NAME_SCORE);
            if is_move {
                sources[source] = true;
                targets[target] = true;
                pairs.push((source, target));
            }
        }
        if pairs.len() == added.len() || pairs.len() == deleted.len() {
            return Ok(pairs);
        }

        steps.next("moves:read-deleted-files");
        let mut sizes = added
            .iter()
            .zip(&targets)
            .filter(|(_, done)| !**done)
            .map(|(file, _)| file.size)
            .collect::<Vec<_>>();
        sizes.sort_unstable();
        let compared = (0..deleted.len())
            .filter(|source| !sources[*source])
            .take(MAX_COMPARED_SOURCES)
            .collect::<Vec<_>>();
        let wanted = compared
            .iter()
            .map(|source| (deleted[*source].blob, sizes.as_slice()))
            .collect::<Vec<_>>();
        let read = self.read_near_blobs(&wanted)?;
        count_read(
            ["moves:deleted-files-read", "moves:deleted-bytes-read"],
            &read,
        );
        let candidates = compared
            .iter()
            .zip(read)
            .filter_map(|(source, read)| read.map(|(size, signature)| (*source, size, signature)))
            .collect::<Vec<_>>();
        steps.next("moves:score-pairs");
        let positions = (0..added.len())
            .filter(|target| !targets[*target])
            .collect::<Vec<_>>();
        let mut scores = crate::parallel::map_ordered(&positions, |target| {
            let file = &added[*target];
            candidates
                .iter()
                .filter(|(source, size, _)| {
                    deleted[*source].is_link == file.is_link && sizes_are_near(file.size, *size)
                })
                .map(|(source, _, old)| (Reverse(old.score(file.signature)), *target, *source))
                .filter(|(Reverse(score), ..)| *score >= MIN_SCORE)
                .collect::<Vec<_>>()
        })
        .concat();
        // The best pair is first. Equal scores keep path order, so the result is repeatable.
        scores.sort_unstable();
        for (_, target, source) in scores {
            if !targets[target] && !sources[source] {
                sources[source] = true;
                targets[target] = true;
                pairs.push((source, target));
            }
        }
        Ok(pairs)
    }

    /// Reads each blob that has a size near one of its listed sizes. The sizes are sorted.
    pub(super) fn read_near_blobs(
        &self,
        files: &[(Oid, &[u64])],
    ) -> Result<Vec<Option<(u64, Signature)>>, GitRepositoryError> {
        self.map_in_workers(files, |repository, files| {
            let odb = repository
                ._repository
                .odb()
                .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
            Ok(files
                .iter()
                .map(|(id, sizes)| {
                    let (size, kind) = odb.read_header(*id).ok()?;
                    let size = size as u64;
                    // The first size that is not too small is the only one to check, except that a
                    // very small file is near every other file.
                    let next = sizes.partition_point(|other| other.saturating_mul(8) < size);
                    let is_near = [sizes.first(), sizes.get(next)]
                        .into_iter()
                        .flatten()
                        .any(|other| sizes_are_near(size, *other));
                    if kind != git2::ObjectType::Blob || !is_near {
                        return None;
                    }
                    Some((size, Signature::new(odb.read(*id).ok()?.data())))
                })
                .collect())
        })
    }
}

pub(super) fn count_read(names: [&'static str; 2], read: &[Option<(u64, Signature)>]) {
    let sizes = read.iter().flatten().map(|(size, _)| *size);
    crate::perf::add(names[0], sizes.clone().count());
    crate::perf::add(names[1], total_bytes(sizes));
}

pub(super) fn total_bytes(sizes: impl Iterator<Item = u64>) -> usize {
    usize::try_from(sizes.sum::<u64>()).unwrap_or(usize::MAX)
}
