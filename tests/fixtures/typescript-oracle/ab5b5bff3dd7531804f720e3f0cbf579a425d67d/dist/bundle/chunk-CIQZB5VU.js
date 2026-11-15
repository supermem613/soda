import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  depotToRepoRel
} from "./chunk-IPXSZ7BA.js";
import {
  dropAssignments,
  lookupBlobsAtBatch,
  mutatePendingIfChanged,
  normalizePath,
  pal,
  pruneEmptyNamedChangelists,
  readPending
} from "./chunk-EV4QPXXP.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/reconcile/missingWorkspaceOpened.ts
import path from "node:path";
function auditMissingWorkspaceOpened(workspaceDir, wtName, repoRoot, opts = {}) {
  const state = readPending(workspaceDir, wtName);
  const records = [];
  for (const [clName, ch] of Object.entries(state.changelists)) {
    if (opts.clName && clName !== opts.clName) {
      continue;
    }
    for (const f of ch.files) {
      const base = classifyMissing(clName, f);
      if (base) {
        records.push(base);
      }
    }
  }
  return { records: annotateHeals(records, repoRoot) };
}
function assertNoMissingWorkspaceOpened(files) {
  const rels = [];
  for (const f of files) {
    if (f.action === "delete") {
      continue;
    }
    if (pathExists(f.workspacePath)) {
      continue;
    }
    rels.push(depotToRepoRel(f.depotPath));
  }
  if (rels.length === 0) {
    return;
  }
  const many = rels.length > 1;
  throw new SodaError({
    sdMessage: many ? `soda: opened file(s) missing from workspace: ${rels.join(", ")}` : `soda: opened file missing from workspace: ${rels[0]}`,
    hint: many ? `Restore the missing files, or run 'sd doctor fix' to drop ghost opens / restore HEAD for missing edits (${rels.length} paths).` : `Restore the file, run 'sd revert ${rels[0]}', or run 'sd doctor fix' to heal missing opened files.`
  });
}
async function repairMissingWorkspaceOpened(workspaceDir, wtName, repoRoot) {
  const result = {
    dropped: [],
    restored: [],
    retained: []
  };
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const base = [];
    for (const [clName, ch] of Object.entries(state.changelists)) {
      for (const f of ch.files) {
        const missing = classifyMissing(clName, f);
        if (missing) {
          base.push(missing);
        }
      }
    }
    if (base.length === 0) {
      return false;
    }
    const byKey = new Map(
      annotateHeals(base, repoRoot).map((r) => [
        `${r.clName}\0${normalizePath(r.workspacePath)}`,
        r
      ])
    );
    let changed = false;
    const now = (/* @__PURE__ */ new Date()).toISOString();
    const beforeClCount = Object.keys(state.changelists).length;
    for (const [clName, ch] of Object.entries(state.changelists)) {
      const before = ch.files.length;
      ch.files = ch.files.filter((f) => {
        const record = byKey.get(`${clName}\0${normalizePath(f.workspacePath)}`);
        if (!record) {
          return true;
        }
        if (pathExists(f.workspacePath)) {
          return true;
        }
        if (record.heal === "restore-head") {
          if (restoreHeadPath(repoRoot, record.repoRel)) {
            result.restored.push(record);
            return true;
          }
          result.retained.push(record);
          return true;
        }
        dropAssignments(state.chunkOwnership, f.depotPath, clName);
        result.dropped.push(record);
        return false;
      });
      if (ch.files.length !== before) {
        ch.updatedAt = now;
        changed = true;
      }
    }
    pruneEmptyNamedChangelists(state);
    return changed || Object.keys(state.changelists).length !== beforeClCount;
  });
  return result;
}
function classifyMissing(clName, f) {
  if (f.action === "delete") {
    return null;
  }
  if (pathExists(f.workspacePath)) {
    return null;
  }
  return {
    clName,
    workspacePath: f.workspacePath,
    depotPath: f.depotPath,
    repoRel: depotToRepoRel(f.depotPath),
    action: f.action,
    heal: "drop"
  };
}
function annotateHeals(records, repoRoot) {
  if (records.length === 0) {
    return records;
  }
  const headSha = readHeadDirect(repoRoot).sha;
  const editRels = records.filter((r) => r.action === "edit").map((r) => r.repoRel);
  const headBlobs = headSha && editRels.length > 0 ? lookupBlobsAtBatch(headSha, editRels, repoRoot) : /* @__PURE__ */ new Map();
  return records.map((r) => {
    if (r.action === "edit") {
      const headBlob = headBlobs.get(r.repoRel) ?? null;
      return {
        ...r,
        heal: headBlob ? "restore-head" : "drop"
      };
    }
    return { ...r, heal: "drop" };
  });
}
function pathExists(absPath) {
  try {
    fs.lstatSync(absPath);
    return true;
  } catch (err) {
    const code = (
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      err.code
    );
    if (code === "ENOENT" || code === "ENOTDIR") {
      return false;
    }
    throw err;
  }
}
function restoreHeadPath(repoRoot, rel) {
  const restore = pal.worktree.checkoutPath("HEAD", rel, repoRoot);
  return restore.status === 0 && pathExists(path.join(repoRoot, ...rel.split("/")));
}

export {
  auditMissingWorkspaceOpened,
  assertNoMissingWorkspaceOpened,
  repairMissingWorkspaceOpened
};
