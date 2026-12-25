use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;

use sha1::{Digest, Sha1};

pub use crate::sidecar::ChunkAssignment;
use crate::sidecar::{OwnershipCheckpoint, OwnershipClaim, OwnershipRegion};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TypedOwnershipRegionKind {
    Keep,
    Edit { cl: String },
    Unresolved { claims: Vec<OwnershipClaim> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypedOwnershipRegion {
    pub base_start: u64,
    pub base_lines: u64,
    pub work_start: u64,
    pub work_lines: u64,
    pub kind: TypedOwnershipRegionKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypedOwnershipResolution {
    pub base: Vec<u8>,
    pub work: Vec<u8>,
    pub regions: Vec<TypedOwnershipRegion>,
}

pub const DEFAULT_CL: &str = "default";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiffSegment {
    Common {
        head_start: usize,
        work_start: usize,
        lines: Vec<Vec<u8>>,
    },
    Change {
        head_start: usize,
        work_start: usize,
        head_lines: Vec<Vec<u8>>,
        new_lines: Vec<Vec<u8>>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangeSegment {
    pub head_start: usize,
    pub work_start: usize,
    pub head_lines: Vec<Vec<u8>>,
    pub new_lines: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Region {
    Keep {
        lines: Vec<Vec<u8>>,
    },
    Edit {
        cl: String,
        head_lines: Vec<Vec<u8>>,
        new_lines: Vec<Vec<u8>>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Edit {
    Common,
    Delete,
    Insert,
}

/// Linear-space Myers divide-and-conquer edit script (`O(N + M)` memory) with
/// prefix/suffix stripping and non-occurring element pruning.
fn edit_script<T: Eq + Hash>(head: &[T], work: &[T]) -> Vec<Edit> {
    let mut prefix = 0;
    let min_len = head.len().min(work.len());
    while prefix < min_len && head[prefix] == work[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    let remaining_min = (head.len() - prefix).min(work.len() - prefix);
    while suffix < remaining_min && head[head.len() - 1 - suffix] == work[work.len() - 1 - suffix] {
        suffix += 1;
    }

    let mut out = Vec::with_capacity(head.len() + work.len());
    out.resize(prefix, Edit::Common);

    let head_mid = &head[prefix..head.len() - suffix];
    let work_mid = &work[prefix..work.len() - suffix];

    if head_mid.is_empty() {
        out.resize(out.len() + work_mid.len(), Edit::Insert);
    } else if work_mid.is_empty() {
        out.resize(out.len() + head_mid.len(), Edit::Delete);
    } else {
        let mut head_intern: HashMap<&T, u32> = HashMap::with_capacity(head_mid.len());
        let mut head_ids = Vec::with_capacity(head_mid.len());
        for item in head_mid {
            let next_id = head_intern.len() as u32;
            let id = *head_intern.entry(item).or_insert(next_id);
            head_ids.push(id);
        }

        let mut work_present = vec![false; head_intern.len()];
        let mut work_filtered = Vec::new();
        let mut work_filtered_positions = Vec::new();
        for (pos, item) in work_mid.iter().enumerate() {
            if let Some(&id) = head_intern.get(item) {
                work_present[id as usize] = true;
                work_filtered.push(id);
                work_filtered_positions.push(pos);
            }
        }

        if work_filtered.is_empty() {
            out.resize(out.len() + head_mid.len(), Edit::Delete);
            out.resize(out.len() + work_mid.len(), Edit::Insert);
        } else {
            let mut head_filtered = Vec::new();
            let mut head_filtered_positions = Vec::new();
            for (pos, &id) in head_ids.iter().enumerate() {
                if work_present[id as usize] {
                    head_filtered.push(id);
                    head_filtered_positions.push(pos);
                }
            }

            let scratch_len = head_filtered.len() + work_filtered.len() + 6;
            let mut v_fwd = vec![-1isize; scratch_len];
            let mut v_bwd = vec![isize::MAX; scratch_len];
            let mut core_edits = Vec::with_capacity(head_filtered.len() + work_filtered.len());
            myers_linear(
                &head_filtered,
                &work_filtered,
                &mut v_fwd,
                &mut v_bwd,
                &mut core_edits,
            );

            let mut head_cursor = 0usize;
            let mut work_cursor = 0usize;
            let mut head_filtered_idx = 0usize;
            let mut work_filtered_idx = 0usize;
            for edit in core_edits {
                match edit {
                    Edit::Common => {
                        let target_head = head_filtered_positions[head_filtered_idx];
                        let target_work = work_filtered_positions[work_filtered_idx];
                        out.resize(out.len() + (target_head - head_cursor), Edit::Delete);
                        out.resize(out.len() + (target_work - work_cursor), Edit::Insert);
                        out.push(Edit::Common);
                        head_cursor = target_head + 1;
                        work_cursor = target_work + 1;
                        head_filtered_idx += 1;
                        work_filtered_idx += 1;
                    }
                    Edit::Delete => {
                        head_filtered_idx += 1;
                    }
                    Edit::Insert => {
                        work_filtered_idx += 1;
                    }
                }
            }
            out.resize(out.len() + (head_mid.len() - head_cursor), Edit::Delete);
            out.resize(out.len() + (work_mid.len() - work_cursor), Edit::Insert);
        }
    }

    out.resize(out.len() + suffix, Edit::Common);
    out
}

fn myers_linear(
    a: &[u32],
    b: &[u32],
    v_fwd: &mut [isize],
    v_bwd: &mut [isize],
    out: &mut Vec<Edit>,
) {
    let mut prefix = 0;
    let min_len = a.len().min(b.len());
    while prefix < min_len && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    let remaining_min = (a.len() - prefix).min(b.len() - prefix);
    while suffix < remaining_min && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }

    out.resize(out.len() + prefix, Edit::Common);
    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];

    if a_mid.is_empty() {
        out.resize(out.len() + b_mid.len(), Edit::Insert);
    } else if b_mid.is_empty() {
        out.resize(out.len() + a_mid.len(), Edit::Delete);
    } else {
        let (x, y, u, v) = find_middle_snake(a_mid, b_mid, v_fwd, v_bwd);
        myers_linear(&a_mid[..x], &b_mid[..y], v_fwd, v_bwd, out);
        out.resize(out.len() + (u - x), Edit::Common);
        myers_linear(&a_mid[u..], &b_mid[v..], v_fwd, v_bwd, out);
    }

    out.resize(out.len() + suffix, Edit::Common);
}

fn find_middle_snake(
    a: &[u32],
    b: &[u32],
    v_fwd: &mut [isize],
    v_bwd: &mut [isize],
) -> (usize, usize, usize, usize) {
    let n = a.len() as isize;
    let m = b.len() as isize;
    let delta = n - m;
    let odd_delta = delta.rem_euclid(2) != 0;
    let max_d = (n + m + 1) / 2;
    let offset = (max_d + 2) as usize;

    v_fwd[offset] = 0;
    v_bwd[offset] = n;

    for d in 1..=max_d {
        let mut k = -d;
        while k <= d {
            let down_x = if k < d {
                let prev = v_fwd[(offset as isize + k + 1) as usize];
                if prev >= 0 && prev <= n && prev - k <= m {
                    Some(prev)
                } else {
                    None
                }
            } else {
                None
            };
            let right_x = if k > -d {
                let prev = v_fwd[(offset as isize + k - 1) as usize];
                let cand = prev + 1;
                if prev >= 0 && cand <= n && cand - k <= m {
                    Some(cand)
                } else {
                    None
                }
            } else {
                None
            };
            let Some(x_start) = (match (down_x, right_x) {
                (Some(dx), Some(rx)) => Some(dx.max(rx)),
                (Some(dx), None) => Some(dx),
                (None, Some(rx)) => Some(rx),
                (None, None) => None,
            }) else {
                v_fwd[(offset as isize + k) as usize] = -1;
                k += 2;
                continue;
            };

            let y_start = x_start - k;
            let mut x = x_start;
            let mut y = y_start;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v_fwd[(offset as isize + k) as usize] = x;

            if odd_delta {
                let c = k - delta;
                if c >= -(d - 1) && c < d {
                    let bwd_x = v_bwd[(offset as isize + c) as usize];
                    if bwd_x != isize::MAX && x >= bwd_x {
                        return (x_start as usize, y_start as usize, x as usize, y as usize);
                    }
                }
            }
            k += 2;
        }

        let mut c = -d;
        while c <= d {
            let k = delta + c;
            let up_x = if c > -d {
                let prev = v_bwd[(offset as isize + c - 1) as usize];
                if prev != isize::MAX && prev >= 0 && prev - k >= 0 {
                    Some(prev)
                } else {
                    None
                }
            } else {
                None
            };
            let left_x = if c < d {
                let prev = v_bwd[(offset as isize + c + 1) as usize];
                let cand = prev - 1;
                if prev != isize::MAX && cand >= 0 && cand - k >= 0 {
                    Some(cand)
                } else {
                    None
                }
            } else {
                None
            };
            let Some(u_end) = (match (up_x, left_x) {
                (Some(ux), Some(lx)) => Some(ux.min(lx)),
                (Some(ux), None) => Some(ux),
                (None, Some(lx)) => Some(lx),
                (None, None) => None,
            }) else {
                v_bwd[(offset as isize + c) as usize] = isize::MAX;
                c += 2;
                continue;
            };

            let v_end = u_end - k;
            let mut x = u_end;
            let mut y = v_end;
            while x > 0 && y > 0 && a[(x - 1) as usize] == b[(y - 1) as usize] {
                x -= 1;
                y -= 1;
            }
            v_bwd[(offset as isize + c) as usize] = x;

            if !odd_delta && k >= -d && k <= d {
                let fwd_x = v_fwd[(offset as isize + k) as usize];
                if fwd_x >= 0 && fwd_x >= x {
                    return (x as usize, y as usize, u_end as usize, v_end as usize);
                }
            }
            c += 2;
        }
    }

    (0, 0, 0, 0)
}

pub fn split_lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(bytes[start..=index].to_vec());
            start = index + 1;
        }
    }
    if start < bytes.len() {
        lines.push(bytes[start..].to_vec());
    }
    lines
}

pub fn join_lines<T: AsRef<[u8]>>(lines: &[T]) -> Vec<u8> {
    let total = lines.iter().map(|line| line.as_ref().len()).sum();
    let mut joined = Vec::with_capacity(total);
    for line in lines {
        joined.extend_from_slice(line.as_ref());
    }
    joined
}

/// Resolves a validated text ownership checkpoint against decoded Rust base/work images.
///
/// # Errors
/// Returns an error for unresolved-file checkpoints, mismatched revisions or images,
/// invalid region and claim identities, or region partitions that do not reconstruct
/// the text images.
pub fn resolve_typed_ownership_checkpoint(
    checkpoint: &OwnershipCheckpoint,
    head: &[u8],
    work: &[u8],
) -> Result<TypedOwnershipResolution, String> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

    let revision = match checkpoint {
        OwnershipCheckpoint::Text(checkpoint) => &checkpoint.revision,
        OwnershipCheckpoint::UnresolvedFile(checkpoint) => &checkpoint.revision,
    };
    let calculated = checkpoint
        .digest()
        .map_err(|error| format!("could not hash checkpoint: {error}"))?;
    if calculated != *revision {
        return Err("checkpoint revision does not match its contents".to_owned());
    }

    let text = match checkpoint {
        OwnershipCheckpoint::Text(checkpoint) => checkpoint,
        OwnershipCheckpoint::UnresolvedFile(_) => {
            return Err("unresolved-file checkpoints cannot be resolved".to_owned());
        }
    };

    let checkpoint_base = crate::sidecar::decode_base64(&text.base)
        .map_err(|error| format!("invalid base image: {error}"))?;
    let checkpoint_work = crate::sidecar::decode_base64(&text.work)
        .map_err(|error| format!("invalid work image: {error}"))?;
    if crate::sidecar::encode_base64(&checkpoint_base) != text.base {
        return Err("non-canonical base64 base image".to_owned());
    }
    if crate::sidecar::encode_base64(&checkpoint_work) != text.work {
        return Err("non-canonical base64 work image".to_owned());
    }
    if checkpoint_base.as_slice() != head {
        return Err("base image does not match the supplied Rust head image".to_owned());
    }
    if checkpoint_work.as_slice() != work {
        return Err("work image does not match the supplied Rust work image".to_owned());
    }

    let base_lines = split_lines(head);
    let work_lines = split_lines(work);
    let mut region_ids = BTreeSet::new();
    let mut base_end = 0_u64;
    let mut work_end = 0_u64;
    let mut regions = Vec::with_capacity(text.regions.len());

    for region in &text.regions {
        let (id, base_start, base_count, work_start, work_count, kind) = match region {
            OwnershipRegion::Keep {
                id,
                base_start,
                base_lines,
                work_start,
                work_lines,
            } => (
                id,
                *base_start,
                *base_lines,
                *work_start,
                *work_lines,
                TypedOwnershipRegionKind::Keep,
            ),
            OwnershipRegion::Edit {
                id,
                base_start,
                base_lines,
                work_start,
                work_lines,
                cl,
            } => {
                if cl.is_empty() {
                    return Err("edit owner must not be empty".to_owned());
                }
                (
                    id,
                    *base_start,
                    *base_lines,
                    *work_start,
                    *work_lines,
                    TypedOwnershipRegionKind::Edit { cl: cl.clone() },
                )
            }
            OwnershipRegion::Unresolved {
                id,
                base_start,
                base_lines,
                work_start,
                work_lines,
                claims,
            } => {
                if claims.is_empty() {
                    return Err("claims must not be empty".to_owned());
                }
                let mut claim_ids = BTreeSet::new();
                for claim in claims {
                    if claim.id.is_empty() || claim.cl.is_empty() {
                        return Err("claim id and cl must not be empty".to_owned());
                    }
                    if !claim_ids.insert(&claim.id) {
                        return Err("duplicate claim identity".to_owned());
                    }
                }
                (
                    id,
                    *base_start,
                    *base_lines,
                    *work_start,
                    *work_lines,
                    TypedOwnershipRegionKind::Unresolved {
                        claims: claims.clone(),
                    },
                )
            }
        };

        if id.is_empty() {
            return Err("region id must not be empty".to_owned());
        }
        if !region_ids.insert(id) {
            return Err("duplicate region identity".to_owned());
        }
        if [base_start, base_count, work_start, work_count]
            .iter()
            .any(|offset| *offset > MAX_SAFE_INTEGER)
        {
            return Err("region offset is not a safe integer".to_owned());
        }
        if base_start != base_end || work_start != work_end {
            return Err("region does not continue the ordered partition".to_owned());
        }
        if base_count == 0 && work_count == 0 {
            return Err("region has no extent".to_owned());
        }

        base_end = base_end
            .checked_add(base_count)
            .ok_or_else(|| "region base extent overflow".to_owned())?;
        work_end = work_end
            .checked_add(work_count)
            .ok_or_else(|| "region work extent overflow".to_owned())?;

        let base_start_index = usize::try_from(base_start)
            .map_err(|_| "region base start exceeds supported size".to_owned())?;
        let base_end_index = usize::try_from(base_end)
            .map_err(|_| "region base end exceeds supported size".to_owned())?;
        let work_start_index = usize::try_from(work_start)
            .map_err(|_| "region work start exceeds supported size".to_owned())?;
        let work_end_index = usize::try_from(work_end)
            .map_err(|_| "region work end exceeds supported size".to_owned())?;
        let base_range = base_lines
            .get(base_start_index..base_end_index)
            .ok_or_else(|| "region exceeds its base image".to_owned())?;
        let work_range = work_lines
            .get(work_start_index..work_end_index)
            .ok_or_else(|| "region exceeds its work image".to_owned())?;
        if matches!(kind, TypedOwnershipRegionKind::Keep) && base_range != work_range {
            return Err("keep region changes bytes".to_owned());
        }

        regions.push(TypedOwnershipRegion {
            base_start,
            base_lines: base_count,
            work_start,
            work_lines: work_count,
            kind,
        });
    }

    if usize::try_from(base_end).ok() != Some(base_lines.len())
        || usize::try_from(work_end).ok() != Some(work_lines.len())
    {
        return Err("region tape does not reconstruct the complete images".to_owned());
    }

    Ok(TypedOwnershipResolution {
        base: head.to_vec(),
        work: work.to_vec(),
        regions,
    })
}

/// Projects a validated checkpoint into native regions without legacy chunk assignments.
/// Preserves the partition and explicit owners without a default or whole-file fallback.
///
/// # Errors
/// Returns an error for invalid checkpoints, stale images, or unresolved ownership.
pub fn resolve_typed_ownership_regions(
    checkpoint: &OwnershipCheckpoint,
    head: &[u8],
    work: &[u8],
) -> Result<Vec<Region>, String> {
    let resolved = resolve_typed_ownership_checkpoint(checkpoint, head, work)?;
    let base_lines = split_lines(&resolved.base);
    let work_lines = split_lines(&resolved.work);
    let region_lines = |lines: &[Vec<u8>], start: u64, count: u64| {
        let end = start
            .checked_add(count)
            .ok_or_else(|| "region extent overflow".to_owned())?;
        let start =
            usize::try_from(start).map_err(|_| "region start exceeds supported size".to_owned())?;
        let end =
            usize::try_from(end).map_err(|_| "region end exceeds supported size".to_owned())?;
        lines
            .get(start..end)
            .map(<[Vec<u8>]>::to_vec)
            .ok_or_else(|| "region exceeds its image".to_owned())
    };
    resolved
        .regions
        .into_iter()
        .map(|region| match region.kind {
            TypedOwnershipRegionKind::Keep => Ok(Region::Keep {
                lines: region_lines(&base_lines, region.base_start, region.base_lines)?,
            }),
            TypedOwnershipRegionKind::Edit { cl } => Ok(Region::Edit {
                cl,
                head_lines: region_lines(&base_lines, region.base_start, region.base_lines)?,
                new_lines: region_lines(&work_lines, region.work_start, region.work_lines)?,
            }),
            TypedOwnershipRegionKind::Unresolved { .. } => Err(format!(
                "unsupported unresolved region at base line {}, work line {}",
                region.base_start, region.work_start
            )),
        })
        .collect()
}

pub fn align_lines(head: &[u8], work: &[u8]) -> Vec<DiffSegment> {
    let head_lines = split_lines(head);
    let work_lines = split_lines(work);
    let head_keys: Vec<&[u8]> = head_lines.iter().map(Vec::as_slice).collect();
    let work_keys: Vec<&[u8]> = work_lines.iter().map(Vec::as_slice).collect();
    let operations = edit_script(&head_keys, &work_keys);
    let mut segments = Vec::new();
    let mut pending_head = Vec::new();
    let mut pending_new = Vec::new();
    let mut common_run = Vec::new();
    let mut head_index = 0;
    let mut work_index = 0;

    for operation in operations {
        match operation {
            Edit::Common => {
                if !pending_head.is_empty() || !pending_new.is_empty() {
                    segments.push(DiffSegment::Change {
                        head_start: 0,
                        work_start: 0,
                        head_lines: pending_head,
                        new_lines: pending_new,
                    });
                    pending_head = Vec::new();
                    pending_new = Vec::new();
                }
                common_run.push(head_lines[head_index].clone());
                head_index += 1;
                work_index += 1;
            }
            Edit::Delete => {
                if !common_run.is_empty() {
                    segments.push(DiffSegment::Common {
                        head_start: 0,
                        work_start: 0,
                        lines: common_run,
                    });
                    common_run = Vec::new();
                }
                pending_head.push(head_lines[head_index].clone());
                head_index += 1;
            }
            Edit::Insert => {
                if !common_run.is_empty() {
                    segments.push(DiffSegment::Common {
                        head_start: 0,
                        work_start: 0,
                        lines: common_run,
                    });
                    common_run = Vec::new();
                }
                pending_new.push(work_lines[work_index].clone());
                work_index += 1;
            }
        }
    }
    if !common_run.is_empty() {
        segments.push(DiffSegment::Common {
            head_start: 0,
            work_start: 0,
            lines: common_run,
        });
    }
    if !pending_head.is_empty() || !pending_new.is_empty() {
        segments.push(DiffSegment::Change {
            head_start: 0,
            work_start: 0,
            head_lines: pending_head,
            new_lines: pending_new,
        });
    }

    let mut head_start = 0;
    let mut work_start = 0;
    for segment in &mut segments {
        match segment {
            DiffSegment::Common {
                head_start: segment_head_start,
                work_start: segment_work_start,
                lines,
            } => {
                *segment_head_start = head_start;
                *segment_work_start = work_start;
                head_start += lines.len();
                work_start += lines.len();
            }
            DiffSegment::Change {
                head_start: segment_head_start,
                work_start: segment_work_start,
                head_lines,
                new_lines,
            } => {
                *segment_head_start = head_start;
                *segment_work_start = work_start;
                head_start += head_lines.len();
                work_start += new_lines.len();
            }
        }
    }
    segments
}

pub fn assign_all(segments: &[DiffSegment], cl: &str) -> Vec<Region> {
    segments
        .iter()
        .map(|segment| match segment {
            DiffSegment::Common { lines, .. } => Region::Keep {
                lines: lines.clone(),
            },
            DiffSegment::Change {
                head_lines,
                new_lines,
                ..
            } => Region::Edit {
                cl: cl.to_owned(),
                head_lines: head_lines.clone(),
                new_lines: new_lines.clone(),
            },
        })
        .collect()
}

pub fn base_blob(regions: &[Region]) -> Vec<u8> {
    let lines: Vec<Vec<u8>> = regions
        .iter()
        .flat_map(|region| match region {
            Region::Keep { lines } => lines.clone(),
            Region::Edit { head_lines, .. } => head_lines.clone(),
        })
        .collect();
    join_lines(&lines)
}

pub fn union_blob(regions: &[Region]) -> Vec<u8> {
    let lines: Vec<Vec<u8>> = regions
        .iter()
        .flat_map(|region| match region {
            Region::Keep { lines } => lines.clone(),
            Region::Edit { new_lines, .. } => new_lines.clone(),
        })
        .collect();
    join_lines(&lines)
}

pub fn materialize_cl_blob(regions: &[Region], cl: &str) -> Vec<u8> {
    let lines: Vec<Vec<u8>> = regions
        .iter()
        .flat_map(|region| match region {
            Region::Keep { lines } => lines.clone(),
            Region::Edit {
                cl: owner,
                head_lines,
                new_lines,
            } => {
                if owner == cl {
                    new_lines.clone()
                } else {
                    head_lines.clone()
                }
            }
        })
        .collect();
    join_lines(&lines)
}

pub fn materialize_excluding_cl_blob(regions: &[Region], cl: &str) -> Vec<u8> {
    let lines: Vec<Vec<u8>> = regions
        .iter()
        .flat_map(|region| match region {
            Region::Keep { lines } => lines.clone(),
            Region::Edit {
                cl: owner,
                head_lines,
                new_lines,
            } => {
                if owner == cl {
                    head_lines.clone()
                } else {
                    new_lines.clone()
                }
            }
        })
        .collect();
    join_lines(&lines)
}

pub fn chunk_signature<T: AsRef<[u8]>, U: AsRef<[u8]>>(
    head_lines: &[T],
    new_lines: &[U],
) -> String {
    let mut digest = Sha1::new();
    for line in head_lines {
        digest.update(line.as_ref());
    }
    digest.update([0]);
    for line in new_lines {
        digest.update(line.as_ref());
    }
    let bytes = digest.finalize();
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
        result.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
    }
    result
}

struct ChangeSegmentRef<'a> {
    head_start: usize,
    head_lines: &'a [Vec<u8>],
    new_lines: &'a [Vec<u8>],
}

pub(crate) fn match_assignments_to_segments(
    segments: &[DiffSegment],
    assignments: &[ChunkAssignment],
) -> (Vec<ResolvedChunkOwner>, Vec<ChunkAssignment>) {
    let change_segments: Vec<ChangeSegmentRef<'_>> = segments
        .iter()
        .filter_map(|segment| match segment {
            DiffSegment::Change {
                head_start,
                head_lines,
                new_lines,
                ..
            } => Some(ChangeSegmentRef {
                head_start: *head_start,
                head_lines: head_lines.as_slice(),
                new_lines: new_lines.as_slice(),
            }),
            DiffSegment::Common { .. } => None,
        })
        .collect();

    let count = change_segments.len();
    let mut owners = vec![None; count];
    let mut used = vec![false; count];
    let mut signatures: Vec<Option<String>> = vec![None; count];

    let mut anchor_index: HashMap<(usize, usize), Vec<usize>> = HashMap::with_capacity(count);
    for (index, segment) in change_segments.iter().enumerate() {
        anchor_index
            .entry((segment.head_start, segment.head_lines.len()))
            .or_default()
            .push(index);
    }

    let mut unmatched = Vec::new();
    for assignment in assignments {
        let anchor = usize::try_from(assignment.head_start)
            .ok()
            .zip(usize::try_from(assignment.head_lines).ok());
        let expected_sig = assignment.sig.as_deref().filter(|sig| !sig.is_empty());
        let matched = anchor
            .and_then(|key| anchor_index.get(&key))
            .and_then(|indices| {
                indices.iter().copied().find(|&index| {
                    if used[index] {
                        return false;
                    }
                    match expected_sig {
                        Some(expected) => {
                            let seg = &change_segments[index];
                            let sig = signatures[index].get_or_insert_with(|| {
                                chunk_signature(seg.head_lines, seg.new_lines)
                            });
                            sig.as_str() == expected
                        }
                        None => true,
                    }
                })
            });
        if let Some(index) = matched {
            used[index] = true;
            owners[index] = Some(assignment.cl.clone());
        } else {
            unmatched.push(assignment);
        }
    }

    let mut unresolved = Vec::new();
    if !unmatched.is_empty() {
        let needs_sig_lookup = unmatched
            .iter()
            .any(|assignment| assignment.sig.as_deref().is_some_and(|sig| !sig.is_empty()));
        let mut sig_index: HashMap<String, Vec<usize>> = HashMap::new();
        if needs_sig_lookup {
            for (index, segment) in change_segments.iter().enumerate() {
                if !used[index] {
                    let sig = signatures[index]
                        .get_or_insert_with(|| {
                            chunk_signature(segment.head_lines, segment.new_lines)
                        })
                        .clone();
                    sig_index.entry(sig).or_default().push(index);
                }
            }
        }
        for assignment in unmatched {
            let candidate = assignment
                .sig
                .as_deref()
                .filter(|sig| !sig.is_empty())
                .and_then(|sig| sig_index.get(sig))
                .and_then(|indices| {
                    let mut live = indices.iter().copied().filter(|&index| !used[index]);
                    let first = live.next()?;
                    if live.next().is_some() {
                        None
                    } else {
                        Some(first)
                    }
                });
            if let Some(index) = candidate {
                used[index] = true;
                owners[index] = Some(assignment.cl.clone());
            } else {
                unresolved.push(assignment.clone());
            }
        }
    }

    let resolved_owners = owners
        .into_iter()
        .map(|owner| match owner {
            Some(cl) => ResolvedChunkOwner::Assigned(cl),
            None => ResolvedChunkOwner::Unresolved,
        })
        .collect();
    (resolved_owners, unresolved)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolvedChunkOwner {
    Assigned(String),
    Unresolved,
}

pub fn resolve_chunk_owners(
    segments: &[DiffSegment],
    assignments: &[ChunkAssignment],
) -> Vec<ResolvedChunkOwner> {
    match_assignments_to_segments(segments, assignments).0
}

fn resolve_owners(
    segments: &[DiffSegment],
    assignments: &[ChunkAssignment],
    fallback_cl: &str,
) -> Vec<String> {
    resolve_chunk_owners(segments, assignments)
        .into_iter()
        .map(|owner| match owner {
            ResolvedChunkOwner::Assigned(cl) => cl,
            ResolvedChunkOwner::Unresolved => fallback_cl.to_owned(),
        })
        .collect()
}

pub fn resolve_regions(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    fallback_cl: &str,
) -> Vec<Region> {
    let segments = align_lines(head, work);
    let owners = resolve_owners(&segments, assignments, fallback_cl);
    let mut change_index = 0;
    segments
        .into_iter()
        .map(|segment| match segment {
            DiffSegment::Common { lines, .. } => Region::Keep { lines },
            DiffSegment::Change {
                head_lines,
                new_lines,
                ..
            } => {
                let cl = owners[change_index].clone();
                change_index += 1;
                Region::Edit {
                    cl,
                    head_lines,
                    new_lines,
                }
            }
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedRange {
    pub start: usize,
    pub count: usize,
}

pub fn owned_chunk_ranges(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    cl: &str,
    fallback_cl: &str,
) -> Vec<OwnedRange> {
    let segments = align_lines(head, work);
    let owners = resolve_owners(&segments, assignments, fallback_cl);
    let mut ranges = Vec::new();
    let mut change_index = 0;
    for segment in segments {
        if let DiffSegment::Change {
            work_start,
            new_lines,
            ..
        } = segment
        {
            if owners[change_index] == cl && !new_lines.is_empty() {
                ranges.push(OwnedRange {
                    start: work_start + 1,
                    count: new_lines.len(),
                });
            }
            change_index += 1;
        }
    }
    ranges
}

pub fn format_owned_ranges(ranges: &[OwnedRange]) -> String {
    ranges
        .iter()
        .map(|range| {
            if range.count <= 1 {
                range.start.to_string()
            } else {
                format!("{}-{}", range.start, range.start + range.count - 1)
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkView {
    pub index: usize,
    pub worktree_start: usize,
    pub worktree_lines: usize,
    pub head_start: usize,
    pub head_lines: usize,
    pub cl: String,
}

pub fn chunk_views_from_segments(
    segments: &[DiffSegment],
    assignments: &[ChunkAssignment],
    fallback_cl: &str,
) -> Vec<ChunkView> {
    let owners = resolve_owners(segments, assignments, fallback_cl);
    let mut views = Vec::new();
    let mut change_index = 0;
    for segment in segments {
        if let DiffSegment::Change {
            head_start,
            work_start,
            head_lines,
            new_lines,
        } = segment
        {
            views.push(ChunkView {
                index: change_index,
                worktree_start: work_start + 1,
                worktree_lines: new_lines.len(),
                head_start: head_start + 1,
                head_lines: head_lines.len(),
                cl: owners[change_index].clone(),
            });
            change_index += 1;
        }
    }
    views
}

pub fn chunk_views(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    fallback_cl: &str,
) -> Vec<ChunkView> {
    let segments = align_lines(head, work);
    chunk_views_from_segments(&segments, assignments, fallback_cl)
}

pub fn unresolved_assignments(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
) -> Vec<ChunkAssignment> {
    let segments = align_lines(head, work);
    match_assignments_to_segments(&segments, assignments).1
}

pub fn drop_assignments(
    ownership: &mut BTreeMap<String, Vec<ChunkAssignment>>,
    depot_path: &str,
    cl: &str,
) {
    let remove = match ownership.get_mut(depot_path) {
        Some(assignments) => {
            assignments.retain(|assignment| assignment.cl != cl);
            assignments.is_empty()
        }
        None => false,
    };
    if remove {
        ownership.remove(depot_path);
    }
}

pub fn drop_all_assignments_for_cl(
    ownership: &mut BTreeMap<String, Vec<ChunkAssignment>>,
    cl: &str,
) {
    let paths: Vec<String> = ownership.keys().cloned().collect();
    for path in paths {
        drop_assignments(ownership, &path, cl);
    }
}

pub fn drop_all_assignments_for_cls<I, S>(
    ownership: &mut BTreeMap<String, Vec<ChunkAssignment>>,
    cls: I,
) where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let cls: BTreeSet<String> = cls.into_iter().map(|cl| cl.as_ref().to_owned()).collect();
    if cls.is_empty() {
        return;
    }
    let paths: Vec<String> = ownership.keys().cloned().collect();
    for path in paths {
        let remove = match ownership.get_mut(&path) {
            Some(assignments) => {
                assignments.retain(|assignment| !cls.contains(&assignment.cl));
                assignments.is_empty()
            }
            None => false,
        };
        if remove {
            ownership.remove(&path);
        }
    }
}

pub fn materialize_with_ownership(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    cl: &str,
    fallback_cl: &str,
) -> Vec<u8> {
    let regions = resolve_regions(head, work, assignments, fallback_cl);
    materialize_cl_blob(&regions, cl)
}

pub fn materialize_excluding_ownership(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    cl: &str,
    fallback_cl: &str,
) -> Vec<u8> {
    let regions = resolve_regions(head, work, assignments, fallback_cl);
    materialize_excluding_cl_blob(&regions, cl)
}

/// Reverts only chunks provably owned by `cl` and refuses when unmatched chunks
/// could be misattributed across changelists.
pub fn materialize_excluding_changelist_strict(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
    cl: &str,
    default_cl: &str,
) -> Result<Vec<u8>, usize> {
    let segments = align_lines(head, work);
    let (owners, unmatched) = match_assignments_to_segments(&segments, assignments);
    let unresolved_chunks = owners
        .iter()
        .filter(|owner| matches!(owner, ResolvedChunkOwner::Unresolved))
        .count();

    if unresolved_chunks > 0 {
        if cl == default_cl {
            if unmatched
                .iter()
                .any(|assignment| assignment.cl != default_cl)
            {
                return Err(unresolved_chunks);
            }
        } else {
            let target_has_matched_chunk = owners.iter().any(
                |owner| matches!(owner, ResolvedChunkOwner::Assigned(assigned) if assigned == cl),
            );
            let target_has_unmatched_assignment =
                unmatched.iter().any(|assignment| assignment.cl == cl);
            if target_has_unmatched_assignment || !target_has_matched_chunk {
                return Err(unresolved_chunks);
            }
        }
    }

    let mut change_index = 0;
    let regions: Vec<Region> = segments
        .into_iter()
        .map(|segment| match segment {
            DiffSegment::Common { lines, .. } => Region::Keep { lines },
            DiffSegment::Change {
                head_lines,
                new_lines,
                ..
            } => {
                let owner = match &owners[change_index] {
                    ResolvedChunkOwner::Assigned(assigned) => assigned.clone(),
                    ResolvedChunkOwner::Unresolved => default_cl.to_owned(),
                };
                change_index += 1;
                Region::Edit {
                    cl: owner,
                    head_lines,
                    new_lines,
                }
            }
        })
        .collect();
    Ok(materialize_excluding_cl_blob(&regions, cl))
}

pub fn change_segments(head: &[u8], work: &[u8]) -> Vec<ChangeSegment> {
    align_lines(head, work)
        .into_iter()
        .filter_map(|segment| match segment {
            DiffSegment::Change {
                head_start,
                work_start,
                head_lines,
                new_lines,
            } => Some(ChangeSegment {
                head_start,
                work_start,
                head_lines,
                new_lines,
            }),
            DiffSegment::Common { .. } => None,
        })
        .collect()
}

pub fn stale_assignments(
    head: &[u8],
    work: &[u8],
    assignments: &[ChunkAssignment],
) -> Vec<ChunkAssignment> {
    let anchors: HashSet<(usize, usize)> = change_segments(head, work)
        .into_iter()
        .map(|segment| (segment.head_start, segment.head_lines.len()))
        .collect();
    assignments
        .iter()
        .filter(|assignment| {
            usize::try_from(assignment.head_start)
                .ok()
                .zip(usize::try_from(assignment.head_lines).ok())
                .is_none_or(|anchor| !anchors.contains(&anchor))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        align_lines, base_blob, change_segments, chunk_signature, chunk_views, drop_assignments,
        format_owned_ranges, join_lines, materialize_excluding_ownership,
        materialize_with_ownership, owned_chunk_ranges, resolve_regions, split_lines,
        stale_assignments, union_blob, ChunkAssignment, ChunkView, DiffSegment, OwnedRange, Region,
    };
    use crate::test_support::Required;
    use sha1::{Digest, Sha1};
    use std::collections::BTreeMap;

    fn assignment(head_start: u64, head_lines: u64, cl: &str) -> ChunkAssignment {
        ChunkAssignment {
            head_start,
            head_lines,
            cl: cl.to_owned(),
            sig: None,
        }
    }

    #[test]
    fn arbitrary_bytes_round_trip_without_line_normalization() {
        let bytes = vec![0, 1, b'\r', b'\n', 255, 2];
        assert_eq!(join_lines(&split_lines(&bytes)), bytes);
        assert_eq!(split_lines(&[]), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn crlf_and_missing_final_newline_round_trip() {
        let bytes = b"one\r\ntwo\r\nthree".to_vec();
        let lines = split_lines(&bytes);
        assert_eq!(
            lines,
            vec![b"one\r\n".to_vec(), b"two\r\n".to_vec(), b"three".to_vec()]
        );
        assert_eq!(join_lines(&lines), bytes);
    }

    #[test]
    fn alignment_reports_insert_delete_replace_with_zero_based_offsets() {
        let head = b"a\nb\nc\n";
        let work = b"a\nB\nc\nx\n";
        let segments = align_lines(head, work);
        assert_eq!(
            segments,
            vec![
                DiffSegment::Common {
                    head_start: 0,
                    work_start: 0,
                    lines: vec![b"a\n".to_vec()],
                },
                DiffSegment::Change {
                    head_start: 1,
                    work_start: 1,
                    head_lines: vec![b"b\n".to_vec()],
                    new_lines: vec![b"B\n".to_vec()],
                },
                DiffSegment::Common {
                    head_start: 2,
                    work_start: 2,
                    lines: vec![b"c\n".to_vec()],
                },
                DiffSegment::Change {
                    head_start: 3,
                    work_start: 3,
                    head_lines: Vec::new(),
                    new_lines: vec![b"x\n".to_vec()],
                },
            ]
        );

        let deleted = align_lines(b"a\nb\nc\n", b"a\nc\n");
        let deleted_segments = change_segments(b"a\nb\nc\n", b"a\nc\n");
        let deleted_change = deleted_segments
            .first()
            .required("delete segment is present");
        assert_eq!(deleted_change.head_lines, vec![b"b\n".to_vec()]);
        assert!(deleted
            .iter()
            .any(|segment| matches!(segment, DiffSegment::Change { new_lines, .. } if new_lines.is_empty())));
    }

    #[test]
    fn alignment_reconstructs_base_and_union_byte_exactly() {
        let head = b"keep\r\nold\n";
        let work = b"keep\r\nnew";
        let regions = resolve_regions(head, work, &[], "default");
        assert_eq!(base_blob(&regions), head);
        assert_eq!(union_blob(&regions), work);
    }

    #[test]
    fn signature_uses_exact_line_bytes_and_one_zero_separator() {
        let head = vec![b"a\r\n".to_vec(), vec![0, 255]];
        let new = vec![b"z\n".to_vec()];
        let mut expected = Sha1::new();
        expected.update(b"a\r\n");
        expected.update([0, 255]);
        expected.update([0]);
        expected.update(b"z\n");
        let expected: String = expected
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(chunk_signature(&head, &new), expected);
        assert_ne!(
            chunk_signature(&head, &new),
            chunk_signature(&[b"a\n".to_vec(), vec![0, 255]], &new)
        );
    }

    #[test]
    fn ownership_rebinds_by_unique_signature_and_leaves_ambiguity_unassigned() {
        let signature = chunk_signature(&[b"b\n".to_vec()], &[b"B\n".to_vec()]);
        let mut rebinding = assignment(99, 1, "one");
        rebinding.sig = Some(signature);
        let rebound = resolve_regions(b"a\nb\nc\n", b"a\nB\nc\n", &[rebinding], "default");
        assert!(rebound.iter().any(|region| matches!(
            region,
            Region::Edit { cl, .. } if cl == "one"
        )));

        let ambiguous_signature = chunk_signature(&[b"a\n".to_vec()], &[b"x\n".to_vec()]);
        let ambiguous = assignment(99, 1, "one");
        let mut ambiguous = ambiguous;
        ambiguous.sig = Some(ambiguous_signature);
        let regions = resolve_regions(b"a\nq\na\n", b"x\nq\nx\n", &[ambiguous], "default");
        assert!(regions.iter().all(|region| match region {
            Region::Keep { .. } => true,
            Region::Edit { cl, .. } => cl == "default",
        }));
    }

    #[test]
    fn per_changelist_materialization_preserves_sibling_edits() {
        let head = b"a\nb\nc\n";
        let work = b"A\nb\nC\n";
        let assignments = vec![assignment(0, 1, "one"), assignment(2, 1, "two")];
        assert_eq!(
            materialize_with_ownership(head, work, &assignments, "one", "default"),
            b"A\nb\nc\n"
        );
        assert_eq!(
            materialize_excluding_ownership(head, work, &assignments, "one", "default"),
            b"a\nb\nC\n"
        );
        assert_eq!(
            union_blob(&resolve_regions(head, work, &assignments, "default")),
            work
        );
    }

    #[test]
    fn named_whole_file_fallback_materializes_into_its_owner() {
        let head = b"a\nb\nc\n";
        let work = b"a\nB\nc\n";

        assert_eq!(
            materialize_with_ownership(head, work, &[], "feature", "feature"),
            work
        );
        assert_eq!(
            materialize_with_ownership(head, work, &[], "default", "feature"),
            head
        );
    }

    #[test]
    fn split_named_file_sends_unassigned_edits_to_default() {
        let head = b"1\n2\n3\n4\n5\n";
        let work = b"1\nB\n3\nD\n5\n";
        let assignments = vec![assignment(1, 1, "feature")];

        assert_eq!(
            materialize_with_ownership(head, work, &assignments, "feature", "default"),
            b"1\nB\n3\n4\n5\n"
        );
        assert_eq!(
            materialize_with_ownership(head, work, &assignments, "default", "default"),
            b"1\n2\n3\nD\n5\n"
        );
    }

    #[test]
    fn stale_assignment_classification_preserves_exact_records() {
        let head = b"a\nb\nc\n";
        let work = b"a\nB\nc\n";
        let live = assignment(1, 1, "feature");
        let stale = assignment(99, 1, "feature");

        assert_eq!(
            stale_assignments(head, work, &[live, stale.clone()]),
            vec![stale]
        );
    }

    #[test]
    fn stale_assignment_classification_detects_changed_span() {
        let head = b"a\nb\nc\n";
        let work = b"a\nB\nc\n";
        let stale = assignment(1, 2, "feature");

        assert_eq!(
            stale_assignments(head, work, std::slice::from_ref(&stale)),
            vec![stale]
        );
    }

    #[test]
    fn views_ranges_and_cleanup_are_deterministic() {
        let head = b"a\nb\nc\nd\n";
        let work = b"a\nB\nc\nD\nE\n";
        let assignments = vec![assignment(1, 1, "one"), assignment(3, 1, "two")];
        assert_eq!(
            chunk_views(head, work, &assignments, "default"),
            vec![
                ChunkView {
                    index: 0,
                    worktree_start: 2,
                    worktree_lines: 1,
                    head_start: 2,
                    head_lines: 1,
                    cl: "one".to_owned(),
                },
                ChunkView {
                    index: 1,
                    worktree_start: 4,
                    worktree_lines: 2,
                    head_start: 4,
                    head_lines: 1,
                    cl: "two".to_owned(),
                },
            ]
        );
        let ranges = owned_chunk_ranges(head, work, &assignments, "two", "default");
        assert_eq!(ranges, vec![OwnedRange { start: 4, count: 2 }]);
        assert_eq!(format_owned_ranges(&ranges), "4-5");

        let mut ownership = BTreeMap::from([(
            "file".to_owned(),
            vec![assignment(0, 1, "one"), assignment(1, 1, "two")],
        )]);
        drop_assignments(&mut ownership, "file", "one");
        let remaining = ownership
            .get("file")
            .required("remaining ownership is present");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].cl, "two");
    }

    #[test]
    fn alignment_handles_large_dissimilar_and_interleaved_files_byte_exactly() {
        let mut head = Vec::new();
        let mut work = Vec::new();
        for index in 0..10_000usize {
            if index % 500 == 0 {
                let shared = format!("anchor-{index:05}\n");
                head.extend_from_slice(shared.as_bytes());
                work.extend_from_slice(shared.as_bytes());
            } else {
                head.extend_from_slice(format!("head-only-line-{index:05}\n").as_bytes());
                work.extend_from_slice(format!("work-only-line-{index:05}\n").as_bytes());
            }
        }
        let segments = align_lines(&head, &work);
        let regions = resolve_regions(&head, &work, &[], "default");
        assert_eq!(base_blob(&regions), head);
        assert_eq!(union_blob(&regions), work);
        assert_eq!(
            segments
                .iter()
                .filter(|segment| matches!(segment, DiffSegment::Common { .. }))
                .count(),
            20
        );

        let mut repeated_head = Vec::new();
        let mut repeated_work = Vec::new();
        for index in 0..1_200usize {
            repeated_head.extend_from_slice(format!("token-{}\n", index % 17).as_bytes());
            repeated_work.extend_from_slice(format!("token-{}\n", (index * 3 + 1) % 17).as_bytes());
        }
        let repeated_regions = resolve_regions(&repeated_head, &repeated_work, &[], "default");
        assert_eq!(base_blob(&repeated_regions), repeated_head);
        assert_eq!(union_blob(&repeated_regions), repeated_work);
    }

    #[test]
    fn ownership_resolution_handles_many_chunks_with_anchor_and_signature_rebind() {
        let mut head = Vec::new();
        let mut work = Vec::new();
        let mut assignments = Vec::new();
        let chunk_count = 400usize;
        for index in 0..chunk_count {
            let keep = format!("keep-{index:04}\n");
            let old_line = format!("old-{index:04}\n");
            let new_line = format!("new-{index:04}\n");
            head.extend_from_slice(keep.as_bytes());
            head.extend_from_slice(old_line.as_bytes());
            work.extend_from_slice(keep.as_bytes());
            work.extend_from_slice(new_line.as_bytes());
            let sig = chunk_signature(&[old_line.into_bytes()], &[new_line.into_bytes()]);
            let owner = if index % 2 == 0 { "alpha" } else { "beta" };
            let head_start = if index % 3 == 0 {
                // Shifted anchor forces signature fallback path.
                (index * 2 + 1 + 10_000) as u64
            } else {
                (index * 2 + 1) as u64
            };
            assignments.push(ChunkAssignment {
                head_start,
                head_lines: 1,
                cl: owner.to_owned(),
                sig: Some(sig),
            });
        }
        let segments = align_lines(&head, &work);
        let owners = super::resolve_chunk_owners(&segments, &assignments);
        assert_eq!(owners.len(), chunk_count);
        for (index, owner) in owners.iter().enumerate() {
            let expected = if index % 2 == 0 { "alpha" } else { "beta" };
            assert_eq!(
                owner,
                &super::ResolvedChunkOwner::Assigned(expected.to_owned())
            );
        }
        assert!(super::unresolved_assignments(&head, &work, &assignments).is_empty());
    }
}
