import { resolutionCachePath } from "./paths.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import type { ResolutionCache, ResolutionCacheEntry } from "../domain/types.js";

// The on-disk schema version this soda writes for resolution-cache.json. A store
// written by a newer soda is refused rather than misread: a resolution is durable
// user intent and an older soda must never silently apply or drop a shape it does
// not understand.
const RESOLUTION_CACHE_VERSION = 1 as const;

function emptyCache(): ResolutionCache {
  return { version: RESOLUTION_CACHE_VERSION, entries: {} };
}

/**
 * Read the content-addressed resolution cache. Strict and fail-loud on an
 * unknown version. A missing store reads as empty. Like conflicts.json and
 * merge-transaction.json this is lock-free by contract: every caller (recordMerge
 * auto-apply, applyResolution record) already holds the WORKSPACE lock, so taking
 * it here would re-enter and deadlock.
 */
export function readResolutionCache(workspaceDir: string): ResolutionCache {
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
 * Look up the durable resolution for a triple. Returns null for an absent key or
 * an absent/empty tripleHash, so a caller can safely query a v1 conflict record
 * that predates content addressing.
 */
export function lookupResolution(workspaceDir: string, tripleHash: string | undefined | null): ResolutionCacheEntry | null {
  if (!tripleHash) {
    return null;
  }
  return readResolutionCache(workspaceDir).entries[tripleHash] ?? null;
}

/**
 * Persist the resolution for a triple (last write wins, so the most recent human
 * decision for a triple is the one that auto-applies). A no-op when the triple
 * key is absent, so a v1 record without a tripleHash is simply not cached.
 */
export function recordResolution(workspaceDir: string, tripleHash: string | undefined | null, entry: ResolutionCacheEntry): void {
  if (!tripleHash) {
    return;
  }
  const cache = readResolutionCache(workspaceDir);
  cache.entries[tripleHash] = entry;
  writeJsonAtomic(resolutionCachePath(workspaceDir), cache);
}
