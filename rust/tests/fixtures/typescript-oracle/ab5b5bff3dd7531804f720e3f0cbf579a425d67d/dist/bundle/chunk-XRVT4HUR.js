import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  lookupBlobAt,
  pal,
  phantomEditPaths,
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";

// src/reconcile/phantomHeal.ts
function phantomDirtyPaths(repoRoot) {
  const status = pal.index.statusFull(repoRoot);
  if (status.status !== 0) {
    return [];
  }
  const candidates = [];
  for (const record of status.stdout.split("\0")) {
    if (record.length < 3) {
      continue;
    }
    const xy = record.slice(0, 2);
    const rel = record.slice(3);
    if (rel.length === 0 || rel.endsWith("/")) {
      continue;
    }
    if (xy !== " M") {
      continue;
    }
    candidates.push(rel);
  }
  return [...phantomEditPaths(repoRoot, candidates)];
}
function statusRecordsWithoutPhantoms(repoRoot, statusStdout, knownPhantoms = phantomDirtyPaths(repoRoot)) {
  const phantoms = new Set(knownPhantoms);
  return statusStdout.split("\0").filter(Boolean).filter((entry) => {
    const xy = entry.slice(0, 2);
    return xy !== " M" || !phantoms.has(entry.slice(3));
  });
}
function healPhantomDirtyPaths(repoRoot) {
  const phantoms = phantomDirtyPaths(repoRoot);
  if (phantoms.length === 0) {
    return [];
  }
  const healed = [];
  for (const rel of phantoms) {
    const blob = lookupBlobAt("HEAD", rel, repoRoot);
    if (blob) {
      try {
        writeWorktreeFiltered(repoRoot, rel, { blobSha: blob });
        healed.push(rel);
        continue;
      } catch {
      }
    }
    const restore = pal.worktree.checkoutPath("HEAD", rel, repoRoot);
    if (restore.status !== 0) {
      throw new Error(`failed to restore phantom-dirty path ${rel}: ${restore.stderr.trim()}`);
    }
    healed.push(rel);
  }
  return healed;
}

export {
  phantomDirtyPaths,
  statusRecordsWithoutPhantoms,
  healPhantomDirtyPaths
};
