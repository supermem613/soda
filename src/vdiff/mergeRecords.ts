import { readConflicts } from "../workspace/conflicts.js";
import { readPending } from "../workspace/pending.js";
import { conflictOwners } from "../commands/conflictView.js";
import { chunksOf } from "../merge/conflictRegions.js";
import { joinLines } from "../chunks/lines.js";
import { fs } from "../platform/hostFs.js";
import path from "node:path";
import type { Chunk, ChunkSide } from "../chunks/materialize3.js";
import type { CarryConflict } from "../domain/types.js";
import type { SdContext } from "../context.js";
import type { VdiffRecord } from "../review/records.js";

/**
 * Build the vdiff DATA for the 3-way merge surface: the flat `kind`-tagged record
 * stream a UX (browser / TUI / agent) renders, mirroring the diff bundle shape.
 * It is a pure projection of the carried conflicts — reads never mutate — and it
 * names every side by REF IDENTITY (`currentRef` / `otherRef`), never positional
 * ours/theirs, so a pane header and an accept selector can never silently flip.
 *
 * Per carried conflict it emits:
 * - one `kind:"merge"` header: the path, every owning changelist, the two side
 *   ref identities (ref + human name), the whole-file `base`/`current`/`other`
 *   pane text, and the `total` / `unresolved` chunk counts; and
 * - one `kind:"mergeChunk"` per conflict region: its content-addressed `chunk`
 *   id, its per-side text, the same identity selectors, its `status`, and the
 *   `accepted` identity ref once decided.
 *
 * The chunk regions are derived on demand via `chunksOf` (never stored). The
 * write side is the single `applyResolution` funnel, reached through the vdiff
 * `/action` handler, so accepting a side here is byte-identical to `sd resolve`.
 */
export function buildMergeRecords(ctx: SdContext): VdiffRecord[] {
  const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const records: VdiffRecord[] = [];

  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    const { chunks } = chunksOf(ctx.repoRoot, c);
    const conflictChunks = chunks.filter((r): r is Extract<Chunk, { kind: "conflict" }> => r.kind === "conflict");
    const currentRef = c.currentRef?.ref ?? null;
    const otherRef = c.otherRef?.ref ?? null;
    const currentName = c.currentRef?.name ?? null;
    const otherName = c.otherRef?.name ?? null;

    records.push({
      kind: "merge",
      path: c.path,
      cl: owners,
      currentRef,
      currentName,
      otherRef,
      otherName,
      base: b64ToText(c.base),
      current: b64ToText(c.ours),
      other: b64ToText(c.theirs),
      // The current worktree projection of the decisions so far. applyResolution
      // re-renders the worktree on every (partial) resolve, so surfacing it here is
      // a true "result" pane without the UX recomputing the projection itself. null
      // means the file is currently deleted by the decisions made so far.
      result: worktreeText(ctx.repoRoot, c.path),
      total: conflictChunks.length,
      unresolved: conflictChunks.filter((r) => c.decisions?.[r.id] === undefined).length,
    });

    let ordinal = 0;
    for (const chunk of conflictChunks) {
      const decision = c.decisions?.[chunk.id];
      records.push({
        kind: "mergeChunk",
        path: c.path,
        chunk: chunk.id,
        ordinal,
        currentRef,
        currentName,
        otherRef,
        otherName,
        base: sideText(chunk.base),
        current: sideText(chunk.ours),
        other: sideText(chunk.theirs),
        status: decision ? "resolved" : "unresolved",
        accepted: decision ? acceptedIdentity(c, decision.ref) : null,
      });
      ordinal++;
    }
  }

  return records;
}

/** Whole-file stored side bytes as text, or null when the side is absent. */
function b64ToText(b64: string | null): string | null {
  return b64 === null ? null : Buffer.from(b64, "base64").toString("utf8");
}

/** A chunk side's text, or null when the side is absent (a delete/modify side). */
function sideText(side: ChunkSide): string | null {
  return side.present ? joinLines(side.lines).toString("utf8") : null;
}

/** Current worktree bytes of a conflicted path as text, or null when the path is
 *  absent (the decisions so far delete the file). The renderer's result pane. */
function worktreeText(repoRoot: string, repoRel: string): string | null {
  const abs = path.join(repoRoot, repoRel);
  return fs.existsSync(abs) ? fs.readFileSync(abs, "utf8") : null;
}

/**
 * Map a stored positional decision back to the IDENTITY ref the UX shows and
 * re-POSTs, so a resolved chunk highlights the same side the accept button names.
 * The inverse of `applyResolution`'s identity->positional mapping.
 */
function acceptedIdentity(c: CarryConflict, positional: "base" | "ours" | "theirs"): string {
  if (positional === "ours") {
    return c.currentRef?.ref ?? "ours";
  }
  if (positional === "theirs") {
    return c.otherRef?.ref ?? "theirs";
  }
  return "base";
}
