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
  assertNotSymlink,
  depotToRepoRel,
  resolveFileArg,
  runCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  dropAssignments,
  ensureChangelist,
  findOpenedFile,
  isValidPendingClName,
  mutatePending,
  normalizePath,
  pruneEmptyNamedChangelists
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError,
  fileNotOpened,
  invalidPendingClName
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/assign.ts
function registerAssign(globals) {
  return async (files, cmdOpts) => {
    return runCommand("assign", globals, async (ctx) => assignFiles(ctx, files, cmdOpts));
  };
}
async function assignFiles(ctx, files, cmdOpts) {
  const target = cmdOpts.c;
  if (!target) {
    throw new SodaError({ sdMessage: "Usage: assign -c <changelist#> files..." });
  }
  if (files.length === 0) {
    throw new SodaError({ sdMessage: "Usage: assign -c <changelist#> files..." });
  }
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  const rs = new ResultSet("assign");
  let assignedAny = false;
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    ensureChangelist(state, target === DEFAULT_CL ? DEFAULT_CL : target);
    const opened = [];
    for (const ch of Object.values(state.changelists)) {
      for (const f of ch.files) {
        opened.push({ rel: depotToRepoRel(f.depotPath), abs: f.workspacePath });
      }
    }
    const { expanded, unmatched } = expandPathArgs(files, opened, invocationWorkingDir(ctx.globals));
    if (unmatched.length > 0) {
      throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
    }
    const seen = /* @__PURE__ */ new Set();
    for (const arg of expanded) {
      const abs = resolveFileArg(arg, ctx);
      assertNotSymlink(abs, depotToRepoRel(toDepotPath(abs, ctx)));
      const key = normalizePath(abs);
      if (seen.has(key)) {
        continue;
      }
      seen.add(key);
      const opened2 = findOpenedFile(state, abs);
      if (!opened2) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      if (opened2.cl === target) {
        rs.addRecord(
          [{ tag: "info", value: `${depotToRepoRel(opened2.file.depotPath)} - already in change ${target}` }],
          `${opened2.file.depotPath} - already in change ${target}`
        );
        continue;
      }
      assignedAny = true;
      const src = state.changelists[opened2.cl];
      src.files = src.files.filter((f) => normalizePath(f.workspacePath) !== key);
      src.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      dropAssignments(state.chunkOwnership, opened2.file.depotPath, opened2.cl);
      opened2.file.auto = false;
      state.changelists[target].files.push(opened2.file);
      state.changelists[target].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(opened2.file.depotPath) },
          { tag: "action", value: "assigned" },
          { tag: "cl", value: target },
          { tag: "from", value: opened2.cl }
        ],
        `${opened2.file.depotPath}#have - assigned; change ${target}`
      );
    }
    pruneEmptyNamedChangelists(state);
    if (cmdOpts.d !== void 0 && assignedAny) {
      state.changelists[target].description = cmdOpts.d;
      state.changelists[target].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
    }
  });
  return rs;
}
export {
  assignFiles,
  registerAssign
};
