import { threeWayMergeBlob } from "./threeWayMerge.js";

/**
 * The three sides of a single-path merge, as raw bytes. A side is `null` when it
 * does not exist for that path: an add has no `base`, a delete has no `ours`, and
 * a delete on the incoming side has no `theirs`.
 */
export interface MergeSides {
  base: Buffer | null;
  ours: Buffer | null;
  theirs: Buffer | null;
}

/**
 * The outcome of merging one path's three sides. The engine NEVER writes the
 * worktree: it returns the bytes the caller should write (or a delete signal),
 * or, on a conflict, the marker bytes the caller must defer until after the
 * conflict record is durable. That deferral is what preserves the `viewFlushed`
 * crash-atomicity ordering (record first, markers second, flip flag third).
 */
export type MergeOutcome =
  | { kind: "clean-write"; bytes: Buffer }
  | { kind: "clean-delete" }
  | { kind: "conflict"; markerBytes: Buffer };

function buffersEqual(a: Buffer | null, b: Buffer | null): boolean {
  if (a === null || b === null) {
    return a === b;
  }
  return a.equals(b);
}

/**
 * Merge one path's `{base, ours, theirs}` sides. The outcome is decided by an
 * explicit state table over which sides exist and how they differ so every
 * conflict shape — edit/edit, add/add, delete/modify, modify/delete — is
 * lossless:
 *
 *   - A clean, disjoint re-apply yields `clean-write` (the merged or our bytes)
 *     or `clean-delete`.
 *   - A real overlap yields `conflict` with the `<<<<<<<` marker bytes so no side
 *     is discarded.
 *
 * The marker bytes are RETURNED, never written, so the caller can persist the
 * structured conflict record before the markers reach the worktree.
 */
export function mergeTips(repoRoot: string, sides: MergeSides): MergeOutcome {
  const { base, ours, theirs } = sides;

  if (ours === null) {
    // We opened the file for delete. Clean when the rebased base did not also
    // change it; otherwise it is a delete/modify (delete/delete is clean).
    if (!(theirs !== null && !buffersEqual(theirs, base))) {
      return { kind: "clean-delete" };
    }
  } else if (base === null) {
    // We added the file. Clean when the rebased base did not also add it, or
    // added byte-identical content.
    if (!(theirs !== null && !buffersEqual(ours, theirs))) {
      return { kind: "clean-write", bytes: ours };
    }
  } else if (buffersEqual(base, theirs)) {
    // HEAD still matches the pre-image. Re-apply our WIP whole-file without
    // running the text merge engine — required for binary payloads and for any
    // side that would otherwise be mis-parsed as text.
    return { kind: "clean-write", bytes: ours };
  } else {
    // We edited a tracked file: 3-way merge against the rebased base.
    const merged = threeWayMergeBlob(repoRoot, ours, base, theirs ?? Buffer.alloc(0));
    if (merged.clean) {
      return { kind: "clean-write", bytes: merged.bytes };
    }
  }

  // Conflict: produce the marker bytes that WILL be materialized so a later pull
  // can tell an untouched conflict from one the user has started editing.
  const markers = threeWayMergeBlob(
    repoRoot,
    ours ?? Buffer.alloc(0),
    base ?? Buffer.alloc(0),
    theirs ?? Buffer.alloc(0),
  );
  return { kind: "conflict", markerBytes: markers.bytes };
}
