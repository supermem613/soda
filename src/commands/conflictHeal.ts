import fs from "node:fs";
import path from "node:path";
import { readConflicts } from "../workspace/conflicts.js";
import { hasConflictMarkers } from "../git/conflictMarkers.js";
import { applyFileMode } from "../merge/fileMode.js";
import type { SdContext } from "../context.js";

/**
 * Re-materialize the worktree markers for any carried conflict whose view was
 * lost to an interrupted reconcile.
 *
 * `sd pull` writes the conflicts.json record with `viewFlushed: false` BEFORE
 * flushing the worktree markers, then flips it to true AFTER. If the process
 * dies between those steps, the durable record survives with `viewFlushed:
 * false` and the worktree file sits at the rebased base with no markers. Left
 * alone, an up-to-date re-pull would treat that base text as new "ours" and drop
 * the real carried edit, and `sd resolve` would clear the record while accepting
 * the base. Since the markers are a derived VIEW of the record (the jj model),
 * re-derive them from `materialized`.
 *
 * `viewFlushed === false` is the durable, unambiguous crash signal: a completed
 * conflict has `viewFlushed: true`, so a later user resolution to the base is
 * NOT mistaken for crash residue. Markers already present means the flush ran
 * (or a later crash after it), so there is nothing to restore. Returns the
 * repo-relative paths whose view was restored.
 */
export function healCarriedConflicts(ctx: SdContext): string[] {
  const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
  const healed: string[] = [];
  for (const c of conflicts) {
    if (c.viewFlushed !== false || c.materialized == null) {
      continue;
    }
    const abs = path.join(ctx.repoRoot, c.path);
    if (fs.existsSync(abs) && hasConflictMarkers(fs.readFileSync(abs))) {
      // The markers were written before the crash; only the flushed flag is
      // stale. The bytes are already correct, but a crash can land between the
      // marker write and the mode apply, so reassert the mode before continuing.
      applyFileMode(abs, c.oursMode ?? c.theirsMode);
      continue;
    }
    // Crash between the record write and the marker flush: restore the view from
    // the durable record so the conflict survives and `ours` is not lost. Restore
    // the side's file mode too, so a later manual resolve commits the right exec
    // bit (matching the mode applied on first materialization).
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, Buffer.from(c.materialized, "base64"));
    applyFileMode(abs, c.oursMode ?? c.theirsMode);
    healed.push(c.path);
  }
  return healed;
}
