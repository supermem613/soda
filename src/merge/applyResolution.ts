import fs from "node:fs";
import path from "node:path";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { hasConflictMarkers } from "../git/conflictMarkers.js";
import { healCarriedConflicts } from "../commands/conflictHeal.js";
import { applyFileMode, currentFileMode } from "./fileMode.js";
import { recordResolution } from "../workspace/resolutionCache.js";
import { SodaError } from "../errors.js";
import type { SdContext } from "../context.js";
import type { CarryConflict } from "../domain/types.js";

/**
 * The single resolution funnel: every surface that clears a carried conflict
 * ends here, and it is the only writer that clears a record. Phase 0 shipped the
 * `take-worktree` variant; Phase 1 adds `take-ref`, which accepts one side of the
 * conflict by its ref identity. bytes / hunk / abort variants land later.
 */
export type ResolutionInput =
  | { kind: "take-worktree"; path: string }
  | { kind: "take-ref"; path: string; ref: string };

export interface ResolutionResult {
  status: "resolved";
  remainingConflicts: number;
}

/**
 * Map a `--accept <ref>` value to the side bytes the record stores. A side is
 * named by IDENTITY (the current side's ref, the other side's ref, or `base`),
 * never positional ours/theirs, so the accepted ref can never silently flip. A
 * null side means that ref deletes the file. Throws with the valid refs listed
 * when the ref does not name a side of this conflict.
 */
function sideForRef(rec: CarryConflict, ref: string): { bytes: Buffer | null; mode: string | null } {
  const candidates: Array<{ ref: string; b64: string | null; mode: string | null }> = [];
  if (rec.currentRef) {
    candidates.push({ ref: rec.currentRef.ref, b64: rec.ours, mode: rec.oursMode ?? null });
  }
  if (rec.otherRef) {
    candidates.push({ ref: rec.otherRef.ref, b64: rec.theirs, mode: rec.theirsMode ?? null });
  }
  candidates.push({ ref: "base", b64: rec.base, mode: rec.baseMode ?? null });

  const hit = candidates.find((c) => c.ref === ref);
  if (!hit) {
    const valid = candidates.map((c) => c.ref).join(", ");
    throw new SodaError({
      sdMessage: `soda: '${ref}' is not a side of the conflict in ${rec.path}.`,
      hint: `Accept one of: ${valid}.`,
    });
  }
  return { bytes: hit.b64 === null ? null : Buffer.from(hit.b64, "base64"), mode: hit.mode };
}

/**
 * Clear one carried conflict. The caller MUST already hold the WORKSPACE lock so
 * the heal, decision, and record clear are atomic against a concurrent pull
 * recording a fresh conflict for this path (writeConflictsDirect deliberately
 * skips locking for the same reason).
 *
 * `take-worktree` accepts the current worktree bytes and refuses while markers
 * remain, so a half-resolved file is never silently marked done. `take-ref`
 * writes the named side's bytes verbatim, replacing any markers, then clears.
 * Both heal a crash-interrupted materialization first so an interrupted conflict
 * is never resolved-to-base.
 */
export function applyResolution(ctx: SdContext, input: ResolutionInput): ResolutionResult {
  const repoRel = input.path;

  // An interrupted reconcile may have left this conflict with no worktree markers
  // (the file sits at the rebased base). Re-materialize from the record first so
  // a resolve refuses on the restored markers instead of silently clearing the
  // conflict and accepting the base bytes.
  healCarriedConflicts(ctx);
  const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
  const rec = conflicts.find((c) => c.path === repoRel);
  if (!rec) {
    throw new SodaError({
      sdMessage: `soda: no carried conflict at ${repoRel}.`,
      hint: "Run 'sd conflicts' to list carried conflicts.",
    });
  }

  const abs = path.join(ctx.repoRoot, repoRel);

  // The resolution that ends up in the worktree, captured so it can be written
  // into the content-addressed cache below. bytes === null means the resolution
  // deletes the file.
  let resolved: { bytes: Buffer | null; mode: string | null; provenance: string };

  if (input.kind === "take-ref") {
    // Accept the named side's bytes verbatim; this overwrites any markers, so no
    // marker-check is needed. Restore the side's file mode so an accepted exec
    // bit survives into the finalized merge.
    const side = sideForRef(rec, input.ref);
    if (side.bytes === null) {
      if (fs.existsSync(abs)) {
        fs.rmSync(abs);
      }
    } else {
      fs.mkdirSync(path.dirname(abs), { recursive: true });
      fs.writeFileSync(abs, side.bytes);
      applyFileMode(abs, side.mode);
    }
    resolved = { bytes: side.bytes, mode: side.mode, provenance: `take-ref:${input.ref}` };
  } else {
    // take-worktree: the current worktree bytes are the resolution; refuse if the
    // file still holds conflict markers.
    const exists = fs.existsSync(abs);
    const content = exists ? fs.readFileSync(abs) : Buffer.alloc(0);
    if (hasConflictMarkers(content)) {
      throw new SodaError({
        sdMessage: `soda: ${repoRel} still contains conflict markers.`,
        hint: "Edit the file to remove the <<<<<<< / ======= / >>>>>>> markers, then run 'sd resolve' again.",
      });
    }
    resolved = exists
      ? { bytes: content, mode: currentFileMode(abs), provenance: "take-worktree" }
      : { bytes: null, mode: null, provenance: "take-worktree" };
  }

  // Record the resolution as durable, content-addressed data keyed by the triple
  // that just cleared. The SAME triple recurring on a later merge auto-applies
  // this resolution (rerere). A record without a tripleHash (legacy v1) is simply
  // not cached. Write the cache BEFORE clearing the conflict record so a failed
  // cache write leaves the record intact and the resolve is retryable, never
  // dropping the record into a lost state. The WORKSPACE lock the caller holds
  // serializes this write.
  recordResolution(ctx.workspaceDir, rec.tripleHash, {
    resolution: resolved.bytes === null ? null : resolved.bytes.toString("base64"),
    mode: resolved.mode,
    provenance: resolved.provenance,
    recordedAt: new Date().toISOString(),
  });

  const remaining = conflicts.filter((c) => c.path !== repoRel);
  writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
    version: 2,
    conflicts: remaining,
  });

  return { status: "resolved", remainingConflicts: remaining.length };
}
