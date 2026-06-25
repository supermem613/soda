import { threeWayMergeBlob } from "./threeWayMerge.js";
import { parseDiff3Markers, type ConflictRegion } from "../chunks/materialize3.js";
import type { CarryConflict } from "../domain/types.js";

function sideBuf(b64: string | null): Buffer {
  return b64 === null ? Buffer.alloc(0) : Buffer.from(b64, "base64");
}

/**
 * Derive the structured conflict regions of a carried conflict ON DEMAND from its
 * stored sides, by re-running the same merge engine in diff3 mode and parsing its
 * output. The regions are never stored (the A3-refined model): the stored
 * `{base, ours, theirs}` blobs are the atomic inputs, and this re-derivation is
 * deterministic, so the region ids are stable across reads and soda versions.
 *
 * Boundaries match the worktree markers exactly because both come from the same
 * `git merge-file` run. A null side (an add has no base; a delete has no ours)
 * participates as empty bytes.
 */
export function conflictRegionsOf(repoRoot: string, c: CarryConflict): ConflictRegion[] {
  const r = threeWayMergeBlob(repoRoot, sideBuf(c.ours), sideBuf(c.base), sideBuf(c.theirs), { diff3: true });
  return parseDiff3Markers(r.bytes, r.markerSize);
}
