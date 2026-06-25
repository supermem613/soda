import { chunksOf, type ConflictSides } from "./conflictRegions.js";
import { markerBlob3, chunkProjection, type Chunk } from "../chunks/materialize3.js";
import { lookupChunkInCache } from "../workspace/resolutionCache.js";
import type { ChunkDecision, ResolutionCache } from "../domain/types.js";

/**
 * The classification of one conflicted file against the per-chunk rerere cache:
 *
 *   - `none`    — no chunk has a cached resolution; the file stays a normal,
 *                 fully unresolved carried conflict.
 *   - `partial` — SOME chunks are cached; the file stays a carried conflict but
 *                 the cached chunks are pre-decided and the worktree markers show
 *                 only the still-unresolved chunks. `decisions` seed the record and
 *                 `markerBytes` are the partial render.
 *   - `full`    — EVERY conflict chunk is cached; the file is fully pre-resolved to
 *                 `bytes`, so the merge path treats it like a whole-file cache hit
 *                 (bake into the tree, no conflict record).
 */
export type ChunkPreResolve =
  | { kind: "none" }
  | { kind: "partial"; decisions: Record<string, ChunkDecision>; markerBytes: Buffer }
  | { kind: "full"; bytes: Buffer };

/**
 * Classify a conflicted file against the per-chunk rerere cache. This is the
 * per-chunk sibling of the whole-file `lookupInCache` auto-apply: it derives the
 * file's chunks on demand and looks each conflict chunk up in the `chunk:`
 * namespace, so an individual chunk auto-resolves even when the WHOLE-file triple
 * differs because some other chunk changed. Pure: it reads the already-loaded
 * cache and never writes.
 *
 * An absent-side conflict (a whole-file add/delete/modify) is left to the
 * whole-file cache: it is one chunk whose resolution is a whole-file delete, which
 * the `file:` namespace already models, so chunk-rerere returns `none` for it
 * rather than competing with the whole-file path.
 */
export function preResolveChunks(
  repoRoot: string,
  cache: ResolutionCache,
  sides: ConflictSides,
  labels?: { ours?: string; theirs?: string },
): ChunkPreResolve {
  const { chunks, markerSize } = chunksOf(repoRoot, sides);
  const conflictChunks = chunks.filter((c): c is Extract<Chunk, { kind: "conflict" }> => c.kind === "conflict");
  if (conflictChunks.length === 0) {
    return { kind: "none" };
  }
  // A whole-file (absent-side) conflict belongs to the whole-file cache.
  const hasAbsentSide = conflictChunks.some((c) => !c.base.present || !c.ours.present || !c.theirs.present);
  if (hasAbsentSide) {
    return { kind: "none" };
  }

  const decisions: Record<string, ChunkDecision> = {};
  for (const c of conflictChunks) {
    const hit = lookupChunkInCache(cache, c.id);
    if (hit) {
      decisions[c.id] = { kind: "take-ref", ref: hit.ref };
    }
  }

  const hitCount = Object.keys(decisions).length;
  if (hitCount === 0) {
    return { kind: "none" };
  }

  const decisionMap = new Map<string, ChunkDecision>(Object.entries(decisions));
  if (hitCount === conflictChunks.length) {
    const projection = chunkProjection(chunks, decisionMap, markerSize, labels);
    // Every present-sided chunk is decided, so the projection is content bytes.
    if (projection !== null && projection.kind === "content") {
      return { kind: "full", bytes: projection.bytes };
    }
    return { kind: "none" };
  }

  return { kind: "partial", decisions, markerBytes: markerBlob3(chunks, decisionMap, markerSize, labels) };
}
