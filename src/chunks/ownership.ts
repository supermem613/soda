import { DEFAULT_CL, type ChunkAssignment } from "../domain/types.js";
import { alignLines, type DiffSegment } from "./align.js";
import { materializeClBlob, materializeExcludingClBlob, type Region } from "./materialize.js";

export type { ChunkAssignment, ChunkOwnership } from "../domain/types.js";

function ownerOf(
  seg: Extract<DiffSegment, { kind: "change" }>,
  assignments: readonly ChunkAssignment[],
  fallbackCl: string,
): string {
  for (const a of assignments) {
    if (a.headStart === seg.headStart && a.headLines === seg.headLines.length) {
      return a.cl;
    }
  }
  return fallbackCl;
}

/**
 * Align HEAD against the worktree and tag each change segment with its owning
 * changelist. A change with no matching assignment belongs to `fallbackCl` (the
 * file's home changelist). A common run is shared. Stale assignments (no
 * segment matches their anchor) are reported by {@link staleAssignments}.
 */
export function resolveRegions(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  fallbackCl: string = DEFAULT_CL,
): Region[] {
  const segments = alignLines(headBytes, workBytes);
  return segments.map((s) =>
    s.kind === "common"
      ? { kind: "keep", lines: s.lines }
      : { kind: "edit", cl: ownerOf(s, assignments, fallbackCl), headLines: s.headLines, newLines: s.newLines },
  );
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
