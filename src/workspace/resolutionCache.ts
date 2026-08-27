import { resolutionCachePath } from "./paths.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import { assertCurrentPersistentStoreById } from "./persistentStores.js";
import type { ResolutionCache, ResolutionCacheEntry, ChunkResolutionEntry } from "../domain/types.js";

// The on-disk schema version this soda writes for resolution-cache.json. v2 is
// the namespaced-key shape (`file:<hash>`, later `chunk:<sig>`); v1 used bare
// `<hash>` keys. Normal reads only accept v2; `sd doctor fix` owns v1 key
// migration so old and new key spaces do not coexist silently.
const RESOLUTION_CACHE_VERSION = 2 as const;

function emptyCache(): ResolutionCache {
  return { version: RESOLUTION_CACHE_VERSION, entries: {} };
}

/**
 * Read the content-addressed resolution cache. Strict and fail-loud on an
 * unknown version. A missing store reads as empty. Like conflicts.json and
 * merge-transaction.json this is lock-free by contract: every caller (recordMerge
 * auto-apply, applyResolution record) already holds the WORKSPACE lock, so taking
 * it here would re-enter and deadlock. A legacy v1 store fails loudly and points
 * at `sd doctor fix`.
 */
export function readResolutionCache(workspaceDir: string): ResolutionCache {
  assertCurrentPersistentStoreById("workspace-resolution-cache", { workspaceDir });
  const cache = readJsonStrict<ResolutionCache>(resolutionCachePath(workspaceDir), emptyCache());
  if (cache.version !== RESOLUTION_CACHE_VERSION) {
    throw new Error(
      `workspace resolution-cache.json is version ${cache.version}, but this soda speaks version ${RESOLUTION_CACHE_VERSION}. ` +
        `Upgrade soda; it will not silently misread a newer resolution cache.`,
    );
  }
  return cache;
}

/**
 * Namespace prefix for whole-file resolution keys. Per-chunk resolutions will use
 * a distinct `chunk:` prefix, so the two cannot collide in the one cache. Legacy
 * caches stored the bare tripleHash; reads fall back to it so an older store is
 * never lost.
 */
const FILE_KEY_PREFIX = "file:";

function fileKey(tripleHash: string): string {
  return `${FILE_KEY_PREFIX}${tripleHash}`;
}

/**
 * Look up a whole-file resolution for a triple in an ALREADY-READ cache object.
 * Reads the namespaced `file:<hash>` key.
 * Use this when a caller has read the cache once (e.g. the recordMerge auto-apply
 * loop) so the namespacing is not bypassed by a raw `entries[...]` access.
 */
export function lookupInCache(cache: ResolutionCache, tripleHash: string | undefined | null): ResolutionCacheEntry | null {
  if (!tripleHash) {
    return null;
  }
  return /* SAFETY: asserted as ResolutionCacheEntry | null. */ (cache.entries[fileKey(tripleHash)] ?? null) as ResolutionCacheEntry | null;
}

/**
 * Look up the durable whole-file resolution for a triple. Returns null for an
 * absent key or an absent/empty tripleHash, so a caller can safely query a v1
 * conflict record that predates content addressing. Reads the namespaced
 * `file:<hash>` key; `sd doctor fix` migrates legacy bare-hash keys first.
 */
export function lookupResolution(workspaceDir: string, tripleHash: string | undefined | null): ResolutionCacheEntry | null {
  return lookupInCache(readResolutionCache(workspaceDir), tripleHash);
}

/**
 * Persist the whole-file resolution for a triple (last write wins, so the most
 * recent human decision for a triple is the one that auto-applies). A no-op when
 * the triple key is absent, so a v1 record without a tripleHash is simply not
 * cached. Always written under the `file:<hash>` namespace.
 */
export function recordResolution(workspaceDir: string, tripleHash: string | undefined | null, entry: ResolutionCacheEntry): void {
  if (!tripleHash) {
    return;
  }
  const cache = readResolutionCache(workspaceDir);
  cache.entries[fileKey(tripleHash)] = entry;
  // Drop any legacy bare-hash entry for the same triple so it cannot shadow or
  // duplicate the namespaced one on a later read.
  delete cache.entries[tripleHash];
  writeJsonAtomic(resolutionCachePath(workspaceDir), cache);
}

/**
 * Namespace prefix for per-chunk resolution keys. A chunk resolution is keyed by
 * the chunk's content-addressed id under this prefix, so it cannot collide with a
 * whole-file `file:` key even if the two hashes happened to be equal.
 */
const CHUNK_KEY_PREFIX = "chunk:";

function chunkKey(chunkId: string): string {
  return `${CHUNK_KEY_PREFIX}${chunkId}`;
}

/**
 * Look up a per-chunk resolution for a chunk id in an ALREADY-READ cache. Returns
 * the accepted side, or null for an absent key / empty id. Reads only the
 * `chunk:<id>` namespace, so it never sees a whole-file entry.
 */
export function lookupChunkInCache(cache: ResolutionCache, chunkId: string | undefined | null): ChunkResolutionEntry | null {
  if (!chunkId) {
    return null;
  }
  const hit = cache.entries[chunkKey(chunkId)];
  return hit ? (/* SAFETY: asserted as ChunkResolutionEntry. */ hit as ChunkResolutionEntry) : null;
}

/**
 * Persist the per-chunk resolution for a chunk id (last write wins). A no-op for
 * an absent id. The chunk id pins the exact three sides, so storing the accepted
 * side positionally is enough to reproduce the resolution on any later merge whose
 * chunk triple recurs byte-identically.
 */
export function recordChunkResolution(
  workspaceDir: string,
  chunkId: string | undefined | null,
  ref: "base" | "ours" | "theirs",
  provenance: string,
): void {
  if (!chunkId) {
    return;
  }
  const cache = readResolutionCache(workspaceDir);
  cache.entries[chunkKey(chunkId)] = { ref, provenance, recordedAt: new Date().toISOString() };
  writeJsonAtomic(resolutionCachePath(workspaceDir), cache);
}
