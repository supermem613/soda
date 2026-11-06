import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  assertCurrentPersistentStoreById,
  readJsonStrict,
  writeJsonAtomic
} from "./chunk-EV4QPXXP.js";
import {
  resolutionCachePath
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/merge/fileMode.ts
function applyFileMode(abs, mode) {
  if (process.platform === "win32") {
    return;
  }
  if (mode !== "100644" && mode !== "100755") {
    return;
  }
  try {
    const base = fs.statSync(abs).mode & 511;
    const next = mode === "100755" ? base | 73 : base & ~73;
    fs.chmodSync(abs, next);
  } catch {
  }
}
function currentFileMode(abs) {
  try {
    if (process.platform !== "win32" && (fs.statSync(abs).mode & 73) !== 0) {
      return "100755";
    }
  } catch {
  }
  return "100644";
}

// src/git/conflictMarkers.ts
function hasConflictMarkers(buf) {
  const text = buf.toString("utf8");
  return /^<{7}/m.test(text) && /^>{7}/m.test(text);
}

// src/commands/conflictHeal.ts
import path from "node:path";
function healCarriedConflicts(ctx) {
  const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
  const healed = [];
  for (const c of conflicts) {
    if (c.viewFlushed !== false || c.materialized == null) {
      continue;
    }
    const abs = path.join(ctx.repoRoot, c.path);
    if (fs.existsSync(abs) && hasConflictMarkers(fs.readFileSync(abs))) {
      applyFileMode(abs, c.oursMode ?? c.theirsMode);
      continue;
    }
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, Buffer.from(c.materialized, "base64"));
    applyFileMode(abs, c.oursMode ?? c.theirsMode);
    healed.push(c.path);
  }
  return healed;
}

// src/workspace/resolutionCache.ts
var RESOLUTION_CACHE_VERSION = 2;
function emptyCache() {
  return { version: RESOLUTION_CACHE_VERSION, entries: {} };
}
function readResolutionCache(workspaceDir) {
  assertCurrentPersistentStoreById("workspace-resolution-cache", { workspaceDir });
  const cache = readJsonStrict(resolutionCachePath(workspaceDir), emptyCache());
  if (cache.version !== RESOLUTION_CACHE_VERSION) {
    throw new Error(
      `workspace resolution-cache.json is version ${cache.version}, but this soda speaks version ${RESOLUTION_CACHE_VERSION}. Upgrade soda; it will not silently misread a newer resolution cache.`
    );
  }
  return cache;
}
var FILE_KEY_PREFIX = "file:";
function fileKey(tripleHash) {
  return `${FILE_KEY_PREFIX}${tripleHash}`;
}
function lookupInCache(cache, tripleHash) {
  if (!tripleHash) {
    return null;
  }
  return (
    /* SAFETY: asserted as ResolutionCacheEntry | null. */
    cache.entries[fileKey(tripleHash)] ?? null
  );
}
function recordResolution(workspaceDir, tripleHash, entry) {
  if (!tripleHash) {
    return;
  }
  const cache = readResolutionCache(workspaceDir);
  cache.entries[fileKey(tripleHash)] = entry;
  delete cache.entries[tripleHash];
  writeJsonAtomic(resolutionCachePath(workspaceDir), cache);
}
var CHUNK_KEY_PREFIX = "chunk:";
function chunkKey(chunkId) {
  return `${CHUNK_KEY_PREFIX}${chunkId}`;
}
function lookupChunkInCache(cache, chunkId) {
  if (!chunkId) {
    return null;
  }
  const hit = cache.entries[chunkKey(chunkId)];
  return hit ? (
    /* SAFETY: asserted as ChunkResolutionEntry. */
    hit
  ) : null;
}
function recordChunkResolution(workspaceDir, chunkId, ref, provenance) {
  if (!chunkId) {
    return;
  }
  const cache = readResolutionCache(workspaceDir);
  cache.entries[chunkKey(chunkId)] = { ref, provenance, recordedAt: (/* @__PURE__ */ new Date()).toISOString() };
  writeJsonAtomic(resolutionCachePath(workspaceDir), cache);
}

export {
  hasConflictMarkers,
  applyFileMode,
  currentFileMode,
  healCarriedConflicts,
  readResolutionCache,
  lookupInCache,
  recordResolution,
  lookupChunkInCache,
  recordChunkResolution
};
