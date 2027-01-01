//! Keeps hunk ownership correct when a submit moves HEAD, and refuses to guess when it cannot.

use std::collections::BTreeSet;

use crate::state::chunks::{
    align_lines, chunk_signature, join_lines, match_assignments_to_segments, materialize_cl_blob,
    resolve_regions, split_lines, ChunkAssignment, DiffSegment, ResolvedChunkOwner,
};

/// A changed line range whose changelist cannot be decided.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UndecidedHunk {
    /// One-based worktree line where the hunk starts.
    pub(crate) start: usize,
    /// Worktree line count. Zero means the hunk only deletes lines.
    pub(crate) lines: usize,
    /// Changelists that have a claim on the hunk.
    pub(crate) claims: Vec<String>,
}

impl std::fmt::Display for UndecidedHunk {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let end = self.start + self.lines.max(1) - 1;
        write!(
            formatter,
            "{}-{end} ({})",
            self.start,
            self.claims.join(", ")
        )
    }
}

/// Lists hunks that a changelist owned before their text was edited again.
///
/// An assignment without a matching hunk is not enough: the user may have undone that change.
/// The HEAD anchor stays valid because submit, the only command that moves HEAD below a split
/// file, rewrites it. So a hunk without an owner that touches the anchor is the edited hunk.
pub(crate) fn undecided_hunks(
    segments: &[DiffSegment],
    assignments: &[ChunkAssignment],
    default_cl: &str,
) -> Vec<UndecidedHunk> {
    edited_hunks_and_claims(segments, assignments, default_cl).0
}

pub(crate) fn edited_hunks_and_claims(
    segments: &[DiffSegment],
    assignments: &[ChunkAssignment],
    default_cl: &str,
) -> (Vec<UndecidedHunk>, Vec<ChunkAssignment>) {
    let (owners, unmatched) = match_assignments_to_segments(segments, assignments);
    if unmatched.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut stale = vec![false; unmatched.len()];
    let mut owners = owners.iter();
    let mut undecided = Vec::new();
    for segment in segments {
        let DiffSegment::Change {
            head_start,
            work_start,
            head_lines,
            new_lines,
        } = segment
        else {
            continue;
        };
        if !matches!(owners.next(), Some(ResolvedChunkOwner::Unresolved)) {
            continue;
        }
        let claims = unmatched
            .iter()
            .zip(&mut stale)
            .filter_map(|(assignment, stale)| {
                if assignment.cl == default_cl
                    || !touches_anchor(assignment, *head_start, head_lines.len())
                {
                    return None;
                }
                *stale = true;
                Some(assignment.cl.clone())
            })
            .collect::<BTreeSet<_>>();
        if !claims.is_empty() {
            undecided.push(UndecidedHunk {
                start: work_start + 1,
                lines: new_lines.len(),
                claims: claims.into_iter().collect(),
            });
        }
    }
    let claims = unmatched
        .into_iter()
        .zip(stale)
        .filter_map(|(assignment, stale)| stale.then_some(assignment))
        .collect();
    (undecided, claims)
}

/// Reports whether an assignment's HEAD range overlaps or borders a hunk's HEAD range.
fn touches_anchor(assignment: &ChunkAssignment, head_start: usize, head_lines: usize) -> bool {
    let start = assignment.head_start;
    let end = start.saturating_add(assignment.head_lines);
    let hunk_start = head_start as u64;
    let hunk_end = hunk_start.saturating_add(head_lines as u64);
    start <= hunk_end && hunk_start <= end
}

/// Builds the bytes that one changelist publishes, or names the hunks it might lose or steal.
///
/// Named changelists refuse their own edited hunks. The default changelist refuses every edited
/// hunk, because an unmatched hunk falls to default and would publish work of another changelist.
pub(crate) fn materialize_owned(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    cl: &str,
    default_cl: &str,
) -> Result<Vec<u8>, Vec<UndecidedHunk>> {
    let segments = align_lines(head, work);
    let mut undecided = undecided_hunks(&segments, assignments, default_cl);
    undecided.retain(|hunk| cl == default_cl || hunk.claims.iter().any(|claim| claim == cl));
    if !undecided.is_empty() {
        return Err(undecided);
    }
    Ok(materialize_cl_blob(
        &resolve_regions(head, work, assignments, default_cl),
        cl,
    ))
}

struct Edit {
    head: (usize, usize),
    work: (usize, usize),
    /// `None` means that the hunk is in default because nothing assigned it.
    owner: Option<String>,
}

/// A run of equal lines: HEAD start, worktree start, and length.
type Run = (usize, usize, usize);

/// Rewrites assignments for the HEAD that `submitted` creates.
///
/// WHY: An assignment is a HEAD position plus a hash of one exact hunk. After a submit the diff
/// can join, split, or slide the remaining hunks although no byte changed, so neither part
/// matches. The regions before the submit give the true position of each remaining edit. Both
/// alignments describe the same two files, so between two points where they agree the new hunks
/// replace exactly the old edits and take their owner.
///
/// `new_head` is the worktree form of the committed content.
pub(crate) fn carry_assignments(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    submitted: &str,
    default_cl: &str,
    new_head: &[u8],
) -> Result<Vec<ChunkAssignment>, Vec<UndecidedHunk>> {
    let segments = align_lines(head, work);
    let (owners, unmatched) = match_assignments_to_segments(&segments, assignments);
    let mut owners = owners.into_iter();
    let mut edits = Vec::new();
    let mut old_runs: Vec<Run> = Vec::new();
    let mut anchors = Vec::new();
    let mut own_head = Vec::new();
    let mut cursor = 0;
    for segment in &segments {
        match segment {
            DiffSegment::Common {
                head_start,
                work_start,
                lines,
            } => {
                anchors.push((*head_start, cursor, lines.len()));
                old_runs.push((cursor, *work_start, lines.len()));
                own_head.extend(lines.iter().map(Vec::as_slice));
                cursor += lines.len();
            }
            DiffSegment::Change {
                head_start,
                work_start,
                head_lines,
                new_lines,
            } => {
                let owner = match owners.next() {
                    Some(ResolvedChunkOwner::Assigned(cl)) => Some(cl),
                    _ => None,
                };
                let published = owner.as_deref().unwrap_or(default_cl) == submitted;
                let kept = if published { new_lines } else { head_lines };
                anchors.push((*head_start, cursor, kept.len()));
                if published {
                    old_runs.push((cursor, *work_start, new_lines.len()));
                } else {
                    edits.push(Edit {
                        head: (cursor, head_lines.len()),
                        work: (*work_start, new_lines.len()),
                        owner,
                    });
                }
                own_head.extend(kept.iter().map(Vec::as_slice));
                cursor += kept.len();
            }
        }
    }
    if edits.is_empty() {
        return Ok(Vec::new());
    }

    // A content filter can change the line count. Line positions then only fit our own text.
    let own_text;
    let new_head = if split_lines(new_head).len() == cursor {
        new_head
    } else {
        own_text = join_lines(&own_head);
        &own_text
    };
    let new_segments = align_lines(new_head, work);
    let new_runs = new_segments
        .iter()
        .filter_map(|segment| match segment {
            DiffSegment::Common {
                head_start,
                work_start,
                lines,
            } => Some((*head_start, *work_start, lines.len())),
            DiffSegment::Change { .. } => None,
        })
        .collect::<Vec<Run>>();
    let agreed = agreed_points(&old_runs, &new_runs);
    let block_of = |head: usize, work: usize| agreed.partition_point(|end| *end <= head + work);

    let mut carried = Vec::new();
    let mut undecided = Vec::new();
    let mut hunks = new_segments
        .iter()
        .filter_map(|segment| match segment {
            DiffSegment::Change {
                head_start,
                work_start,
                head_lines,
                new_lines,
            } => Some((*head_start, *work_start, head_lines, new_lines)),
            DiffSegment::Common { .. } => None,
        })
        .peekable();
    let mut edits = edits.as_slice();
    while let Some((head_start, work_start, _, _)) = hunks.peek() {
        let block = block_of(*head_start, *work_start);
        let skipped = edits.partition_point(|edit| block_of(edit.head.0, edit.work.0) < block);
        edits = &edits[skipped..];
        let size = edits.partition_point(|edit| block_of(edit.head.0, edit.work.0) == block);
        let (block_edits, rest) = edits.split_at(size);
        edits = rest;
        let mut block_hunks = Vec::new();
        while let Some(hunk) = hunks.next_if(|(head, work, _, _)| block_of(*head, *work) == block) {
            block_hunks.push(hunk);
        }

        let name = |edit: &Edit| edit.owner.clone().unwrap_or_else(|| default_cl.to_owned());
        let claims = block_edits.iter().map(name).collect::<BTreeSet<_>>();
        let mut placed = BTreeSet::new();
        let mut decided = Vec::new();
        for (head_start, work_start, head_lines, new_lines) in &block_hunks {
            let owners = if claims.len() <= 1 {
                claims.clone()
            } else {
                block_edits
                    .iter()
                    .filter(|edit| {
                        overlaps(edit.head, (*head_start, head_lines.len()))
                            || overlaps(edit.work, (*work_start, new_lines.len()))
                    })
                    .map(name)
                    .collect()
            };
            if owners.len() == 1 || claims.is_empty() {
                placed.extend(owners.iter().cloned());
                decided.push((*head_start, *head_lines, *new_lines, owners));
            }
        }
        if decided.len() != block_hunks.len() || placed != claims {
            undecided.extend(block_hunks.iter().map(|(_, work_start, _, new_lines)| {
                UndecidedHunk {
                    start: work_start + 1,
                    lines: new_lines.len(),
                    claims: claims.iter().cloned().collect(),
                }
            }));
            continue;
        }
        for (head_start, head_lines, new_lines, owners) in decided {
            for cl in owners {
                let explicit = block_edits
                    .iter()
                    .any(|edit| edit.owner.as_deref() == Some(cl.as_str()));
                if explicit {
                    carried.push(ChunkAssignment {
                        head_start: head_start as u64,
                        head_lines: head_lines.len() as u64,
                        cl,
                        sig: Some(chunk_signature(head_lines, new_lines)),
                    });
                }
            }
        }
    }
    if !undecided.is_empty() {
        return Err(undecided);
    }

    // Edited hunks of other changelists keep their claim, so their own submit still refuses.
    for mut assignment in unmatched {
        if assignment.cl == submitted {
            continue;
        }
        let old_start = usize::try_from(assignment.head_start).unwrap_or(usize::MAX);
        let index = anchors.partition_point(|(start, _, _)| *start <= old_start);
        if let Some((start, moved, lines)) = index.checked_sub(1).and_then(|at| anchors.get(at)) {
            assignment.head_start = (moved + (old_start - start).min(*lines)) as u64;
        }
        carried.push(assignment);
    }
    Ok(carried)
}

fn overlaps(left: (usize, usize), right: (usize, usize)) -> bool {
    left.0 < right.0 + right.1 && right.0 < left.0 + left.1
}

/// Returns the end of each stretch where both alignments pair the same lines, as line sums.
/// Both paths only move forward, so the sum of the two positions orders all points.
fn agreed_points(left: &[Run], right: &[Run]) -> Vec<usize> {
    let (mut left_at, mut right_at) = (0, 0);
    let mut ends = Vec::new();
    while let (Some(a), Some(b)) = (left.get(left_at), right.get(right_at)) {
        let (a_end, b_end) = (a.0 + a.2, b.0 + b.2);
        let start = a.0.max(b.0);
        let end = a_end.min(b_end);
        if start <= end && a.1 + b.0 == b.1 + a.0 {
            ends.push(end + a.1 + (end - a.0));
        }
        if a_end <= b_end {
            left_at += 1;
        } else {
            right_at += 1;
        }
    }
    ends
}

/// Drops outdated assignments that touch a hunk which the user has just assigned or released.
pub(crate) fn forget_edited_claims(
    segments: &[DiffSegment],
    assignments: &mut Vec<ChunkAssignment>,
    head_start: usize,
    head_lines: usize,
) -> Vec<ChunkAssignment> {
    let (_, unmatched) = match_assignments_to_segments(segments, assignments);
    let forgotten = unmatched
        .into_iter()
        .filter(|assignment| touches_anchor(assignment, head_start, head_lines))
        .collect::<Vec<_>>();
    assignments.retain(|assignment| !forgotten.contains(assignment));
    forgotten
}

/// Explains why a command stopped at hunks that were edited after their assignment.
pub(crate) fn edited_hunks_message(action: &str, path: &str, hunks: &[UndecidedHunk]) -> String {
    format!(
        "{action}: {path} has lines that were edited after they were assigned: {}. Assign them again with `sd chunk -c <changelist> {path}:<start>-<end>`, or release them with `sd chunk -u {path}:<start>-<end>`",
        list(hunks)
    )
}

/// Explains why a submit stopped because it would join hunks of different changelists.
pub(crate) fn joined_hunks_message(
    changelist: &str,
    path: &str,
    hunks: &[UndecidedHunk],
) -> String {
    format!(
        "cannot submit changelist '{changelist}': the submit would join lines of other changelists into one chunk in {path}: {}. Submit one of those changelists first, or put these lines in one changelist with `sd chunk`",
        list(hunks)
    )
}

fn list(hunks: &[UndecidedHunk]) -> String {
    hunks
        .iter()
        .map(UndecidedHunk::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{carry_assignments, materialize_owned, undecided_hunks};
    use crate::state::chunks::{
        align_lines, change_segments, chunk_signature, chunk_views, split_lines, ChunkAssignment,
    };
    use crate::test_support::Required;

    const DEFAULT: &str = "default";

    fn text(lines: &[&str]) -> Vec<u8> {
        lines
            .iter()
            .flat_map(|line| format!("{line}\n").into_bytes())
            .collect()
    }

    fn assign(head: &[u8], work: &[u8], owners: &[&str]) -> Vec<ChunkAssignment> {
        let segments = change_segments(head, work);
        assert_eq!(segments.len(), owners.len(), "one owner for each hunk");
        segments
            .iter()
            .zip(owners)
            .filter(|(_, owner)| **owner != DEFAULT)
            .map(|(segment, owner)| ChunkAssignment {
                head_start: segment.head_start as u64,
                head_lines: segment.head_lines.len() as u64,
                cl: (*owner).to_owned(),
                sig: Some(chunk_signature(&segment.head_lines, &segment.new_lines)),
            })
            .collect()
    }

    fn owners(head: &[u8], work: &[u8], assignments: &[ChunkAssignment]) -> Vec<String> {
        chunk_views(head, work, assignments, DEFAULT)
            .into_iter()
            .map(|view| view.cl)
            .collect()
    }

    /// Maps each new line that occurs once in both files to its changelist.
    fn unique_line_owners(
        head: &[u8],
        work: &[u8],
        assignments: &[ChunkAssignment],
    ) -> BTreeMap<Vec<u8>, String> {
        let mut counts = BTreeMap::new();
        for line in split_lines(head).into_iter().chain(split_lines(work)) {
            *counts.entry(line).or_insert(0) += 1;
        }
        change_segments(head, work)
            .into_iter()
            .zip(owners(head, work, assignments))
            .flat_map(|(segment, owner)| {
                segment
                    .new_lines
                    .into_iter()
                    .map(move |line| (line, owner.clone()))
            })
            .filter(|(line, _)| counts.get(line) == Some(&1))
            .collect()
    }

    #[test]
    fn carry_keeps_the_owner_when_hunks_have_the_same_text() {
        let head = text(&["1", "2", "3", "4", "5", "6"]);
        let work = text(&["1", "new", "2", "3", "same", "4", "5", "same", "6"]);
        let assignments = assign(&head, &work, &["one", "two", "three"]);
        let next = materialize_owned(&head, &work, &assignments, "one", DEFAULT).required("one");
        assert_eq!(
            owners(&next, &work, &assignments),
            [DEFAULT, DEFAULT],
            "the old records alone cannot find two equal hunks after the submit"
        );
        let carried = carry_assignments(&head, &work, &assignments, "one", DEFAULT, &next)
            .required("carry equal hunks");
        assert_eq!(owners(&next, &work, &carried), ["two", "three"]);
    }

    #[test]
    fn edited_hunk_blocks_its_owner_and_default_but_not_other_changelists() {
        let head = text(&["1", "2", "3", "4", "5", "6", "7"]);
        let assigned = text(&["1", "B", "3", "4", "5", "F", "7"]);
        let assignments = assign(&head, &assigned, &["one", "two"]);
        let work = text(&["1", "B", "B2", "3", "4", "5", "F", "7"]);

        let undecided = undecided_hunks(&align_lines(&head, &work), &assignments, DEFAULT);
        assert_eq!(undecided.len(), 1);
        assert_eq!((undecided[0].start, undecided[0].lines), (2, 2));
        assert_eq!(undecided[0].claims, ["one"]);
        for blocked in ["one", DEFAULT] {
            assert_eq!(
                materialize_owned(&head, &work, &assignments, blocked, DEFAULT),
                Err(undecided.clone())
            );
        }
        let next = materialize_owned(&head, &work, &assignments, "two", DEFAULT).required("two");
        assert_eq!(next, text(&["1", "2", "3", "4", "5", "F", "7"]));

        // The claim survives the submit, so changelist one still cannot lose its lines silently.
        let carried =
            carry_assignments(&head, &work, &assignments, "two", DEFAULT, &next).required("carry");
        assert_eq!(
            undecided_hunks(&align_lines(&next, &work), &carried, DEFAULT),
            undecided
        );
    }

    #[test]
    fn undone_hunk_does_not_block_a_submit() {
        let head = text(&["1", "2", "3", "4", "5", "6", "7"]);
        let assigned = text(&["1", "B", "3", "4", "5", "F", "7"]);
        let assignments = assign(&head, &assigned, &["one", "two"]);
        let work = text(&["1", "2", "3", "4", "5", "F", "G"]);
        assert_eq!(
            undecided_hunks(&align_lines(&head, &work), &assignments[..1], DEFAULT),
            []
        );
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut value = self.0;
            value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((value ^ (value >> 31)) % limit as u64) as usize
        }
    }

    /// Submits every changelist in random order and checks each step against a plain model: an edit
    /// belongs to a changelist until that changelist is submitted, and no submit may change that.
    /// A small line alphabet gives many equal lines, which is where the diff moves its hunks.
    #[test]
    fn carry_never_moves_a_line_to_another_changelist() {
        const CASES: usize = 2_000;
        const CHANGELISTS: [&str; 4] = [DEFAULT, "one", "two", "three"];
        let (mut submits, mut refused, mut lost_before, mut checked_lines) = (0, 0, 0, 0);
        for case in 0..CASES {
            let mut random = Random(case as u64);
            let alphabet = [2, 5, 12, 60][random.below(4)];
            let line = |random: &mut Random| format!("{}\n", random.below(alphabet)).into_bytes();
            let count = 6 + random.below(40);
            let base = (0..count).map(|_| line(&mut random)).collect::<Vec<_>>();
            let mut edited = Vec::new();
            for old in &base {
                match random.below(8) {
                    0 => edited.push(line(&mut random)),
                    1 => {}
                    2 => {
                        for _ in 0..=random.below(3) {
                            edited.push(line(&mut random));
                        }
                        edited.push(old.clone());
                    }
                    _ => edited.push(old.clone()),
                }
            }
            let mut head = base.concat();
            let work = edited.concat();
            let names = change_segments(&head, &work)
                .iter()
                .map(|_| CHANGELISTS[random.below(4)])
                .collect::<Vec<_>>();
            let mut assignments = assign(&head, &work, &names);
            let mut pending = names.iter().copied().collect::<BTreeSet<_>>();
            while !pending.is_empty() {
                let index = random.below(pending.len());
                let cl = *pending.iter().nth(index).required("pending changelist");
                let next = materialize_owned(&head, &work, &assignments, cl, DEFAULT)
                    .required("no hunk was edited");
                assert_ne!(next, head, "case {case}: {cl} had lines but submits none");
                submits += 1;
                let Ok(carried) = carry_assignments(&head, &work, &assignments, cl, DEFAULT, &next)
                else {
                    refused += 1;
                    break;
                };
                pending.remove(cl);
                let expected = pending
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect::<BTreeSet<_>>();
                let mut lines = unique_line_owners(&head, &work, &assignments);
                lines.retain(|_, owner| owner != cl);
                let now = unique_line_owners(&next, &work, &carried);
                for (line, owner) in &lines {
                    assert_eq!(now.get(line), Some(owner), "case {case}: line owner");
                }
                checked_lines += lines.len();
                let actual = owners(&next, &work, &carried)
                    .into_iter()
                    .collect::<BTreeSet<_>>();
                assert_eq!(actual, expected, "case {case}: after the submit of {cl}");
                let old = owners(&next, &work, &assignments)
                    .into_iter()
                    .collect::<BTreeSet<_>>();
                lost_before += usize::from(old != expected);
                head = next;
                assignments = carried;
            }
            if pending.is_empty() {
                assert_eq!(
                    head, work,
                    "case {case}: all submits together give the worktree"
                );
            }
        }
        assert!(
            lost_before > 0,
            "the old records must fail on some of these cases, or this test proves nothing"
        );
        assert!(
            checked_lines > 0,
            "some cases must have lines that occur once"
        );
        assert!(
            refused * 20 < submits,
            "a refusal must stay rare: {refused} of {submits}"
        );
    }
}
