import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { writeWorktreeFiltered } from "../git/materialize.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { hasConflictMarkers } from "../git/conflictMarkers.js";
import { healCarriedConflicts } from "../commands/conflictHeal.js";
import { applyFileMode, currentFileMode } from "./fileMode.js";
import { recordResolution, recordChunkResolution } from "../workspace/resolutionCache.js";
import { chunksOf } from "./conflictRegions.js";
import { markerBlob3, chunkProjection, type Chunk } from "../chunks/materialize3.js";
import { SodaError } from "../errors.js";
import type { SdContext } from "../context.js";
import type { CarryConflict, ChunkDecision } from "../domain/types.js";

/**
 * The single resolution funnel: every surface that clears a carried conflict
 * ends here, and it is the only writer that clears a record. `take-worktree`
 * accepts the worktree bytes; `take-ref` accepts one whole side by ref identity;
 * `take-chunk-ref` accepts one CHUNK by ref identity, leaving the rest of the file
 * conflicted until every chunk is decided.
 */
export type ResolutionInput =
  | { kind: "take-worktree"; path: string }
  | { kind: "take-ref"; path: string; ref: string }
  | { kind: "take-chunk-ref"; path: string; chunkId: string; ref: string };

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
type SideForRefResultContract = { bytes: Buffer | null; mode: string | null };
function sideForRef(rec: CarryConflict, ref: string): SideForRefResultContract {
  const resolvedRef = resolveRoleRef(rec, ref);
  const candidates: Array<{ ref: string; b64: string | null; mode: string | null }> = [];
  if (rec.currentRef) {
    candidates.push({ ref: rec.currentRef.ref, b64: rec.ours, mode: rec.oursMode ?? null });
  }
  if (rec.otherRef) {
    candidates.push({ ref: rec.otherRef.ref, b64: rec.theirs, mode: rec.theirsMode ?? null });
  }
  candidates.push({ ref: "base", b64: rec.base, mode: rec.baseMode ?? null });

  const hit = candidates.find((c) => c.ref === resolvedRef);
  if (!hit) {
    const valid = candidates.map((c) => c.ref).join(", ");
    throw new SodaError({
      sdMessage: `soda: '${ref}' is not a side of the conflict in ${rec.path}.`,
      hint: `Accept one of: ${valid}.`,
    });
  }
  return { bytes: hit.b64 === null ? null : Buffer.from(hit.b64, "base64"), mode: hit.mode };
}

function resolveRoleRef(rec: CarryConflict, ref: string): string {
  if (ref === "current") {
    return rec.currentRef?.ref ?? ref;
  }
  if (ref === "incoming") {
    return rec.otherRef?.ref ?? ref;
  }
  return ref;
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

  if (input.kind === "take-chunk-ref") {
    return applyChunkResolution(ctx, rec, conflicts, input.chunkId, input.ref);
  }

  // The resolution that ends up in the worktree, captured so it can be written
  // into the content-addressed cache below. bytes === null means the resolution
  // deletes the file.
  type ResolvedValueContract = { bytes: Buffer | null; mode: string | null; provenance: string };
let resolved: ResolvedValueContract;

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
      writeWorktreeFiltered(ctx.repoRoot, repoRel, { bytes: side.bytes });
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

/**
 * Map a `--accept <ref>` identity (the current side's ref, the other side's ref,
 * or `base`) to the region's positional side. The CLI/agent always names a side
 * by IDENTITY; the stored decision is positional (`ours`/`theirs`/`base`) so it
 * stays bound to the content-addressed region regardless of which stream is
 * "current" on a later operation.
 */
function identityToPositional(rec: CarryConflict, ref: string): "base" | "ours" | "theirs" {
  const resolvedRef = resolveRoleRef(rec, ref);
  if (resolvedRef === rec.currentRef?.ref) {
    return "ours";
  }
  if (resolvedRef === rec.otherRef?.ref) {
    return "theirs";
  }
  if (resolvedRef === "base") {
    return "base";
  }
  const valid = [rec.currentRef?.ref, rec.otherRef?.ref, "base"].filter(Boolean).join(", ");
  throw new SodaError({
    sdMessage: `soda: '${ref}' is not a side of the conflict in ${rec.path}.`,
    hint: `Accept one of: ${valid}.`,
  });
}

/**
 * Accept one chunk by ref identity. The decision is recorded on the record (keyed
 * by the content-addressed chunk id) and the worktree is RE-RENDERED from
 * `(chunks, decisions)` so it always reflects the structured state, never the
 * other way round. The file stays a carried conflict until EVERY chunk is decided;
 * only then does it clear the record and cache the whole-file resolution (a delete
 * when the decided chunk took an absent side), matching the path-level finalize
 * model.
 */
function applyChunkResolution(
  ctx: SdContext,
  rec: CarryConflict,
  conflicts: CarryConflict[],
  chunkId: string,
  ref: string,
): ResolutionResult {
  const abs = path.join(ctx.repoRoot, rec.path);
  const { chunks, markerSize } = chunksOf(ctx.repoRoot, rec);
  const conflictChunks = chunks.filter((r): r is Extract<Chunk, { kind: "conflict" }> => r.kind === "conflict");
  if (!conflictChunks.some((r) => r.id === chunkId)) {
    const ids = conflictChunks.map((r) => r.id).join(", ");
    throw new SodaError({
      sdMessage: `soda: ${rec.path} has no conflict chunk '${chunkId}'.`,
      hint: `Run 'sd conflicts -c' to list chunk ids. Chunks: ${ids}.`,
    });
  }

  const positional = identityToPositional(rec, ref);
  const decisionMap = new Map<string, ChunkDecision>(Object.entries(rec.decisions ?? {}));
  decisionMap.set(chunkId, { kind: "take-ref", ref: positional });
  const newDecisions = Object.fromEntries(decisionMap);
  const labels = { ours: rec.currentRef?.ref, theirs: rec.otherRef?.ref };
  const mode = rec.oursMode ?? rec.theirsMode ?? null;
  const projection = chunkProjection(chunks, decisionMap, markerSize, labels);

  if (projection !== null) {
    // Every chunk decided: the file is fully resolved. Write the worktree, cache
    // the whole-file resolution, then clear the record (worktree -> cache ->
    // clear, mirroring take-ref so a failed clear leaves a retryable resolved
    // file). A `deleted` projection (a chunk took an absent side, i.e. a delete/
    // modify resolved toward the deleting side) removes the file and caches a null
    // resolution, exactly as the whole-file take-ref delete path does, never a
    // silent empty file.
    if (projection.kind === "deleted") {
      if (fs.existsSync(abs)) {
        fs.rmSync(abs);
      }
      recordResolution(ctx.workspaceDir, rec.tripleHash, {
        resolution: null,
        mode: null,
        provenance: `take-chunk-refs:${Object.values(newDecisions).map((d) => d.ref).join(",")}`,
        recordedAt: new Date().toISOString(),
      });
    } else {
      writeWorktreeFiltered(ctx.repoRoot, rec.path, { bytes: projection.bytes });
      applyFileMode(abs, mode);
      recordResolution(ctx.workspaceDir, rec.tripleHash, {
        resolution: projection.bytes.toString("base64"),
        mode,
        provenance: `take-chunk-refs:${Object.values(newDecisions).map((d) => d.ref).join(",")}`,
        recordedAt: new Date().toISOString(),
      });
      // Teach each per-chunk decision to the chunk rerere cache (the per-chunk
      // moat): a later merge whose WHOLE-file triple differs because some OTHER
      // chunk changed can still auto-resolve these chunks when their triple
      // recurs. Only present-sided interior chunks are recorded; an absent-side
      // (delete) chunk is a whole-file outcome the `file:` cache already holds, so
      // it is reached by the `deleted` branch above and never here. Recording at
      // the all-decided clear point (not at each partial decide) avoids teaching a
      // decision the user reversed before finalizing.
      for (const c of conflictChunks) {
        const d = newDecisions[c.id];
        if (d && c.base.present && c.ours.present && c.theirs.present) {
          recordChunkResolution(ctx.workspaceDir, c.id, d.ref, `take-chunk-ref:${ref}`);
        }
      }
    }
    const remaining = conflicts.filter((c) => c.path !== rec.path);
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 3, conflicts: remaining });
    return { status: "resolved", remainingConflicts: remaining.length };
  }

  // Partial resolution: keep the record with the updated decisions and re-render
  // the worktree under the record-first / markers-second / flip ordering, so a
  // crash between writes leaves a recoverable record, never a marker file with no
  // record. A partial projection can never include an absent decided side (absence
  // is whole-file, a single chunk that decides to all-decided), so the render is
  // always content bytes. `materialized` is updated to the new projection so heal
  // restores the CURRENT partial view rather than the stale all-unresolved one.
  const rendered = markerBlob3(chunks, decisionMap, markerSize, labels);
  const materialized = rendered.toString("base64");
  const updatedUnflushed = conflicts.map((c) =>
    c.path === rec.path ? { ...c, decisions: newDecisions, materialized, viewFlushed: false } : c,
  );
  writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 3, conflicts: updatedUnflushed });
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  // Conflict-marker content is synthesized working-state, not committed git
  // content, so it is written raw. It is meant to diverge from HEAD until the
  // user resolves it, so filter-materialization would be wrong here.
  fs.writeFileSync(abs, rendered);
  applyFileMode(abs, mode);
  const updatedFlushed = conflicts.map((c) =>
    c.path === rec.path ? { ...c, decisions: newDecisions, materialized, viewFlushed: true } : c,
  );
  writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 3, conflicts: updatedFlushed });
  return { status: "resolved", remainingConflicts: conflicts.length };
}
