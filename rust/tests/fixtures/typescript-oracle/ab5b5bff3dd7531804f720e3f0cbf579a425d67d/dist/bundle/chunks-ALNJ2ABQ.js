import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  expandPathArgs
} from "./chunk-S4HSREWN.js";
import "./chunk-RU7DOJJ5.js";
import {
  invocationWorkingDir
} from "./chunk-ANZCHQB5.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  previewAutoDiscoveredPending,
  resolveFileArg,
  runReadCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  chunkViews,
  readHeadWorktreeForm,
  readPending
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/chunks.ts
import path from "node:path";
function registerChunks(globals) {
  return async (file) => {
    return runReadCommand("chunks", globals, async (ctx) => {
      const pending = previewAutoDiscoveredPending(
        readPending(ctx.workspaceDir, ctx.wtName),
        ctx.repoRoot,
        void 0,
        void 0,
        { persistExplicitRebase: false }
      ).pending;
      const rs = new ResultSet("chunks");
      const byDepot = /* @__PURE__ */ new Map();
      for (const ch of Object.values(pending.changelists)) {
        for (const f of ch.files) {
          if (f.action === "edit" && f.type === "text" && !byDepot.has(f.depotPath)) {
            byDepot.set(f.depotPath, f);
          }
        }
      }
      const filterDepots = /* @__PURE__ */ new Set();
      if (file) {
        const openedRefs = [...byDepot.values()].map((opened) => ({
          rel: depotToRepoRel(opened.depotPath),
          abs: opened.workspacePath
        }));
        const { expanded, unmatched } = expandPathArgs([file], openedRefs, invocationWorkingDir(ctx.globals));
        if (unmatched.length > 0) {
          throw new Error(`soda: no opened files match ${unmatched.join(", ")}`);
        }
        for (const expandedPath of expanded) {
          filterDepots.add(toDepotPath(resolveFileArg(expandedPath, ctx), ctx));
        }
      }
      for (const [depot, f] of byDepot) {
        if (filterDepots.size > 0 && !filterDepots.has(depot)) {
          continue;
        }
        const rel = path.relative(ctx.repoRoot, f.workspacePath).split(path.sep).join("/");
        const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
        if (headBytes === null || !fs.existsSync(f.workspacePath)) {
          continue;
        }
        const workBytes = fs.readFileSync(f.workspacePath);
        const assignments = pending.chunkOwnership?.[depot] ?? [];
        const repoRel = depotToRepoRel(depot);
        for (const c of chunkViews(headBytes, workBytes, assignments)) {
          rs.addRecord(
            [
              { tag: "path", value: repoRel },
              { tag: "index", value: c.index },
              { tag: "worktreeStart", value: c.worktreeStart },
              { tag: "worktreeLines", value: c.worktreeLines },
              { tag: "headStart", value: c.headStart },
              { tag: "headLines", value: c.headLines },
              { tag: "cl", value: c.cl }
            ],
            `${repoRel}:${c.worktreeStart}` + (c.worktreeLines > 1 ? `-${c.worktreeStart + c.worktreeLines - 1}` : "") + ` - change ${c.cl}`
          );
        }
      }
      return rs;
    });
  };
}
export {
  registerChunks
};
