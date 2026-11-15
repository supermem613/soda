import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  conflictOwners
} from "./chunk-EUUHL6ZT.js";
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  depotToRepoRel,
  depotToWorkspace,
  emitAutoDiscoveryWarnings,
  repoRelative,
  resolveFileArg,
  resolveFileType,
  retireConsumedOpened,
  runReadCommand,
  streamDefaultDiscovery
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  fileVisibleForChangelist,
  formatOwnedRanges,
  normalizePath,
  ownedChunkRanges,
  readHeadWorktreeForm,
  readPending,
  readPendingStaleOpenedDiagnostics,
  unresolvedAssignments,
  writeJsonAtomic
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  pendingPath
} from "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/chunks/display.ts
import path from "node:path";
function ownedChunksLabel(chunkOwnership, repoRoot, depotPath, workspacePath, action, type, cl) {
  if (action !== "edit" || type !== "text") {
    return null;
  }
  const assignments = chunkOwnership?.[depotPath];
  if (!assignments || assignments.length === 0) {
    return null;
  }
  const rel = path.relative(repoRoot, workspacePath).split(path.sep).join("/");
  const headBytes = readHeadWorktreeForm(repoRoot, rel);
  if (headBytes === null || !fs.existsSync(workspacePath)) {
    return null;
  }
  const workBytes = fs.readFileSync(workspacePath);
  const ranges = ownedChunkRanges(headBytes, workBytes, assignments, cl, DEFAULT_CL);
  return ranges.length > 0 ? formatOwnedRanges(ranges) : null;
}
function unresolvedChunkWarnings(chunkOwnership, repoRoot) {
  const out = [];
  for (const depotPath of Object.keys(chunkOwnership ?? {})) {
    const assignments = chunkOwnership[depotPath];
    let abs;
    try {
      abs = depotToWorkspace(depotPath, repoRoot);
    } catch {
      continue;
    }
    const rel = path.relative(repoRoot, abs).split(path.sep).join("/");
    const headBytes = readHeadWorktreeForm(repoRoot, rel);
    if (headBytes === null || !fs.existsSync(abs)) {
      continue;
    }
    const workBytes = fs.readFileSync(abs);
    const unresolved = unresolvedAssignments(headBytes, workBytes, assignments);
    if (unresolved.length > 0) {
      const cls = [...new Set(unresolved.map((a) => a.cl))].join(", ");
      out.push(
        `soda: chunk assignment(s) for ${depotToRepoRel(depotPath)} no longer match any change (${cls}); those chunks fell back to default. Reassign with sd chunk.`
      );
    }
  }
  return out;
}

// src/commands/openedCollapse.ts
var OPENED_COLLAPSE_THRESHOLD = 1024;
function createOpenedCollapse(scopeRel = "", threshold = OPENED_COLLAPSE_THRESHOLD) {
  const scopeRelNorm = normalizePath(scopeRel);
  const scopeDepth = scopeRel ? scopeRel.split("/").length : 0;
  const groups = /* @__PURE__ */ new Map();
  const collapsedKeys = /* @__PURE__ */ new Set();
  let buffered = [];
  let visibleCount = 0;
  const inScope = (rel) => {
    if (!scopeRelNorm) {
      return true;
    }
    const n = normalizePath(rel);
    return n === scopeRelNorm || n.startsWith(`${scopeRelNorm}/`);
  };
  const consider = (cand) => {
    if (!inScope(cand.rel)) {
      return;
    }
    visibleCount += 1;
    const segs = cand.rel.split("/");
    if (segs.length <= scopeDepth + 1) {
      buffered.push(cand);
      return;
    }
    const dir = segs.slice(0, scopeDepth + 1).join("/");
    const key = normalizePath(dir);
    const entry = groups.get(key);
    const nextCount = (entry?.count ?? 0) + 1;
    if (entry) {
      entry.count = nextCount;
    } else {
      groups.set(key, { dir, count: nextCount });
    }
    if (collapsedKeys.has(key)) {
      return;
    }
    if (nextCount > threshold) {
      collapsedKeys.add(key);
      buffered = buffered.filter((c) => c.dirKey !== key);
      return;
    }
    cand.dirKey = key;
    buffered.push(cand);
  };
  const snapshot = () => ({
    buffered,
    collapsedDirs: [...collapsedKeys].flatMap((key) => {
      const group = groups.get(key);
      return group === void 0 ? [] : [{ dir: group.dir, count: group.count }];
    }).sort((a, b) => a.dir.localeCompare(b.dir)),
    visibleCount
  });
  return { consider, snapshot };
}

// src/commands/opened.ts
function readOpenedBlockMetadata(ch) {
  const blocks = Array.isArray(ch.blocks) ? ch.blocks : [];
  const submitBlocks = blocks.filter((block) => block?.op === "submit");
  const reason = submitBlocks.map((block) => block.reason).find((value) => isRuntimeString(value) && value.length > 0);
  const metadata = {
    blockedOperations: submitBlocks.length > 0 ? ["submit"] : []
  };
  if (reason !== void 0) {
    metadata.reason = reason;
  }
  return metadata;
}
function registerOpened(globals) {
  return async (pathArg, cmdOpts) => {
    return runReadCommand("opened", globals, async (ctx) => {
      await retireConsumedOpened(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
      const scopeRel = pathArg !== void 0 ? repoRelative(resolveFileArg(pathArg, ctx), ctx) : "";
      const scopeRelNorm = normalizePath(scopeRel);
      const inScope = (rel) => {
        if (!scopeRelNorm) {
          return true;
        }
        const n = normalizePath(rel);
        return n === scopeRelNorm || n.startsWith(`${scopeRelNorm}/`);
      };
      const io = globals.host ?? productionHost;
      const renderer = createProgressRenderer({
        err: {
          write: (chunk) => {
            io.err(chunk);
            return true;
          }
        },
        isTTY: process.stderr.isTTY,
        columns: process.stderr.columns
      });
      const emitProgress = (message) => {
        renderer.emit({ command: "opened", phase: "scan", message });
      };
      const changelists = [];
      const conflicts = [];
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const skipKeys = /* @__PURE__ */ new Set();
      const skipDepots = /* @__PURE__ */ new Set();
      for (const ch of Object.values(pending.changelists)) {
        for (const f of ch.files) {
          skipKeys.add(normalizePath(f.workspacePath));
          skipDepots.add(f.depotPath);
        }
      }
      let discoveryWarnings = [];
      try {
        const cls = cmdOpts.c ? [cmdOpts.c] : Object.keys(pending.changelists);
        for (const cl of cls) {
          const ch = pending.changelists[cl];
          if (!ch) {
            continue;
          }
          const description = (ch.description ?? "").split(/\r?\n/)[0] || "";
          const blockMetadata = readOpenedBlockMetadata(ch);
          const collapse = createOpenedCollapse(scopeRel);
          const consider = collapse.consider;
          for (const f of ch.files) {
            if (!fileVisibleForChangelist(pending, ctx.repoRoot, cl, f)) {
              continue;
            }
            consider({
              rel: depotToRepoRel(f.depotPath),
              action: f.action,
              type: f.type,
              depotPath: f.depotPath,
              workspacePath: f.workspacePath,
              haveRev: f.haveRev ?? "0",
              dirKey: ""
            });
          }
          if (cl === DEFAULT_CL) {
            const streamed = await streamDefaultDiscovery(
              ctx.repoRoot,
              scopeRel || void 0,
              skipKeys,
              skipDepots,
              (d) => {
                consider({
                  rel: d.rel,
                  action: d.action,
                  type: d.type,
                  depotPath: d.depot,
                  workspacePath: d.abs,
                  haveRev: d.action === "add" ? "0" : "head",
                  dirKey: ""
                });
              },
              emitProgress
            );
            discoveryWarnings = streamed.warnings;
            if (streamed.rebase.size > 0) {
              let rebased = false;
              for (const other of Object.values(pending.changelists)) {
                for (const f of other.files) {
                  if (f.auto === true) {
                    continue;
                  }
                  const abs = streamed.rebase.get(f.depotPath);
                  if (abs !== void 0 && normalizePath(f.workspacePath) !== normalizePath(abs)) {
                    f.workspacePath = abs;
                    rebased = true;
                  }
                }
              }
              if (rebased && scopeRel === "") {
                writeJsonAtomic(pendingPath(ctx.workspaceDir, ctx.wtName), pending);
              }
            }
          }
          const { buffered, collapsedDirs, visibleCount } = collapse.snapshot();
          if (visibleCount === 0) {
            continue;
          }
          const exactType = buffered.length <= OPENED_COLLAPSE_THRESHOLD;
          const files = [];
          for (const c of buffered) {
            const rev = c.haveRev === "0" ? "1" : "head";
            const chunks = ownedChunksLabel(pending.chunkOwnership, ctx.repoRoot, c.depotPath, c.workspacePath, c.action, c.type, cl);
            const type = c.action === "delete" || !exactType ? c.type : resolveFileType(c.workspacePath);
            const file = {
              path: c.rel,
              rev,
              action: c.action,
              type
            };
            if (chunks) {
              file.chunks = chunks;
            }
            files.push(file);
          }
          const blockRecord = {
            cl,
            description,
            files
          };
          if (collapsedDirs.length > 0) {
            blockRecord.collapsedDirs = collapsedDirs;
          }
          if (blockMetadata.blockedOperations.length > 0) {
            blockRecord.blockedOperations = blockMetadata.blockedOperations;
          }
          if (blockMetadata.reason !== void 0) {
            blockRecord.reason = blockMetadata.reason;
          }
          if (blockMetadata.markedAt !== void 0) {
            blockRecord.markedAt = blockMetadata.markedAt;
          }
          changelists.push(blockRecord);
        }
        const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
        const scoped = (cmdOpts.c ? carried.filter((c) => conflictOwners(pending, c).includes(cmdOpts.c)) : carried).filter((c) => inScope(c.path));
        for (const c of scoped) {
          conflicts.push({ path: c.path, cls: conflictOwners(pending, c) });
        }
      } finally {
        renderer.done();
      }
      const diagnostics = readPendingStaleOpenedDiagnostics(pending, ctx.repoRoot).filter((d) => inScope(d.path));
      emitAutoDiscoveryWarnings(discoveryWarnings);
      for (const w of unresolvedChunkWarnings(pending.chunkOwnership, ctx.repoRoot)) {
        process.stderr.write(`${w}
`);
      }
      return new StructuredResult("opened", { changelists, conflicts, diagnostics });
    });
  };
}
export {
  registerOpened
};
