import crypto from "node:crypto";
import { DEFAULT_CL, type ChunkAssignment } from "../domain/types.js";
import { alignLines, type DiffSegment } from "./align.js";
import { materializeClBlob, materializeExcludingClBlob, type Region } from "./materialize.js";

export type { ChunkAssignment, ChunkOwnership } from "../domain/types.js";

type ChangeSegment = Extract<DiffSegment, { kind: "change" }>;

/**
 * Content signature of a change chunk: its HEAD pre-image bytes and worktree
 * post-image bytes. Stable across line-number shifts caused by edits elsewhere
 * in the file, so it can rebind a chunk whose position anchor went stale.
 */
export function chunkSignature(headLines: readonly Buffer[], newLines: readonly Buffer[]): string {
  const h = crypto.createHash("sha1");
  h.update(Buffer.concat(headLines as Buffer[]));
  h.update(Buffer.from([0]));
  h.update(Buffer.concat(newLines as Buffer[]));
  return h.digest("hex");
}

/**
 * Owner of each change segment, in order. Matching is assignment-centric so no
 * segment is claimed twice: exact position anchor first, then a unique content-
 * signature rebind for assignments whose anchor moved. Unclaimed segments get
 * `fallbackCl`.
 */
function resolveOwners(
  segments: readonly DiffSegment[],
  assignments: readonly ChunkAssignment[],
  fallbackCl: string,
): string[] {
  const changeSegs: ChangeSegment[] = segments.filter((s): s is ChangeSegment => s.kind === "change");
  const owner = new Array<string | undefined>(changeSegs.length);
  const used = new Set<number>();

  const unmatched: ChunkAssignment[] = [];
  for (const a of assignments) {
    const idx = changeSegs.findIndex(
      (s, i) => !used.has(i) && s.headStart === a.headStart && s.headLines.length === a.headLines,
    );
    if (idx >= 0) {
      used.add(idx);
      owner[idx] = a.cl;
    } else {
      unmatched.push(a);
    }
  }

  for (const a of unmatched) {
    if (!a.sig) {
      continue;
    }
    const candidates: number[] = [];
    for (let i = 0; i < changeSegs.length; i++) {
      if (used.has(i)) {
        continue;
      }
      if (chunkSignature(changeSegs[i].headLines, changeSegs[i].newLines) === a.sig) {
        candidates.push(i);
      }
    }
    if (candidates.length === 1) {
      used.add(candidates[0]);
      owner[candidates[0]] = a.cl;
    }
  }

  // Build with an explicit loop: `owner` is a sparse array and Array.map would
  // skip its holes, leaving never-assigned segments without the fallback owner.
  const result: string[] = [];
  for (let i = 0; i < changeSegs.length; i++) {
    result.push(owner[i] ?? fallbackCl);
  }
  return result;
}

/**
 * Align HEAD against the worktree and decide which changelist owns each change
 * segment. See {@link resolveOwners} for the matching rules.
 */
export function resolveRegions(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  fallbackCl: string = DEFAULT_CL,
): Region[] {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  let ci = 0;
  return segments.map((s) => {
    if (s.kind === "common") {
      return { kind: "keep", lines: s.lines };
    }
    const cl = owners[ci];
    ci++;
    return { kind: "edit", cl, headLines: s.headLines, newLines: s.newLines };
  });
}

/** A contiguous run of worktree lines a changelist owns, 1-based inclusive. */
export interface OwnedRange {
  start: number;
  count: number;
}

/**
 * The worktree line ranges changelist `cl` owns in a file, for display. Used by
 * opened/status to show which chunks of a split file belong where.
 */
export function ownedChunkRanges(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  cl: string,
  fallbackCl: string = DEFAULT_CL,
): OwnedRange[] {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  const changeSegs: ChangeSegment[] = segments.filter((s): s is ChangeSegment => s.kind === "change");
  const out: OwnedRange[] = [];
  for (let i = 0; i < changeSegs.length; i++) {
    if (owners[i] === cl && changeSegs[i].newLines.length > 0) {
      out.push({ start: changeSegs[i].workStart + 1, count: changeSegs[i].newLines.length });
    }
  }
  return out;
}

/** Render owned ranges compactly: single lines as "2", runs as "2-4". */
export function formatOwnedRanges(ranges: readonly OwnedRange[]): string {
  return ranges.map((r) => (r.count <= 1 ? `${r.start}` : `${r.start}-${r.start + r.count - 1}`)).join(",");
}

/**
 * The bytes changelist `cl` contributes for a file, honoring chunk ownership.
 * Unassigned changes belong to `fallbackCl`: pass the submitting CL itself for a
 * whole-file changelist, or default for a chunk-split file whose remainder
 * stays in default.
 */
export function materializeWithOwnership(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  cl: string,
  fallbackCl: string = DEFAULT_CL,
): Buffer {
  return materializeClBlob(resolveRegions(headBytes, workBytes, assignments, fallbackCl), cl);
}

/**
 * The worktree bytes with changelist `cl`'s chunks removed but every other
 * changelist's kept. This is what `revert -c <cl>` writes so reverting one
 * changelist never discards a sibling's chunks of the same file.
 */
export function materializeExcludingOwnership(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  cl: string,
  fallbackCl: string = DEFAULT_CL,
): Buffer {
  return materializeExcludingClBlob(resolveRegions(headBytes, workBytes, assignments, fallbackCl), cl);
}

/** The current change segments of a file, for assignment and inspection. */
export function changeSegments(headBytes: Buffer, workBytes: Buffer): Array<Extract<DiffSegment, { kind: "change" }>> {
  return alignLines(headBytes, workBytes).filter((s): s is Extract<DiffSegment, { kind: "change" }> => s.kind === "change");
}

/** Assignments whose anchor no longer matches any current change segment. */
export function staleAssignments(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
): ChunkAssignment[] {
  const segs = changeSegments(headBytes, workBytes);
  return assignments.filter((a) => !segs.some((s) => s.headStart === a.headStart && s.headLines.length === a.headLines));
}
