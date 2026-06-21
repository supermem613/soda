import { joinLines } from "./lines.js";

/**
 * A reconstruction region in worktree order. soda owns this representation; it
 * is NOT a git diff hunk (git's term for its own diff blocks). `keep` is HEAD
 * content unchanged from every
 * changelist's point of view. `edit` is a change owned by exactly ONE
 * changelist that rewrites its HEAD pre-image (`headLines`) to its worktree
 * post-image (`newLines`). A pure insertion has empty `headLines`; a pure
 * deletion has empty `newLines`. Every line buffer carries its own terminator
 * so the three projections below are byte-exact.
 *
 * The model enforces the core invariant structurally: an `edit` region names a
 * single `cl`, so two changelists can never own the same region. Two
 * changelists wanting different content for the same HEAD line is therefore
 * unrepresentable and must be refused at assignment time rather than silently
 * resolved here.
 */
export type Region =
  | { kind: "keep"; lines: Buffer[] }
  | { kind: "edit"; cl: string; headLines: Buffer[]; newLines: Buffer[] };

/** HEAD blob: the pre-image of every region. */
export function baseBlob(regions: readonly Region[]): Buffer {
  const out: Buffer[] = [];
  for (const r of regions) {
    if (r.kind === "keep") {
      out.push(...r.lines);
    } else {
      out.push(...r.headLines);
    }
  }
  return joinLines(out);
}

/** Worktree blob: the union of every changelist's edits (post-image of all). */
export function unionBlob(regions: readonly Region[]): Buffer {
  const out: Buffer[] = [];
  for (const r of regions) {
    if (r.kind === "keep") {
      out.push(...r.lines);
    } else {
      out.push(...r.newLines);
    }
  }
  return joinLines(out);
}

/**
 * The blob for ONE changelist: HEAD with only `cl`'s edits applied. A region
 * owned by any other changelist reverts to its HEAD pre-image, because from
 * `cl`'s perspective that region is unchanged. This is the byte source that
 * submit, pack, and shelve consume in place of a raw worktree read.
 */
export function materializeClBlob(regions: readonly Region[], cl: string): Buffer {
  const out: Buffer[] = [];
  for (const r of regions) {
    if (r.kind === "keep") {
      out.push(...r.lines);
    } else if (r.cl === cl) {
      out.push(...r.newLines);
    } else {
      out.push(...r.headLines);
    }
  }
  return joinLines(out);
}

/**
 * The blob with one changelist's edits EXCLUDED but every other changelist's
 * kept. This is what `revert -c <cl>` writes back to the worktree so reverting
 * one changelist never discards a sibling changelist's edits to the same file.
 */
export function materializeExcludingClBlob(regions: readonly Region[], cl: string): Buffer {
  const out: Buffer[] = [];
  for (const r of regions) {
    if (r.kind === "keep") {
      out.push(...r.lines);
    } else if (r.cl === cl) {
      out.push(...r.headLines);
    } else {
      out.push(...r.newLines);
    }
  }
  return joinLines(out);
}
