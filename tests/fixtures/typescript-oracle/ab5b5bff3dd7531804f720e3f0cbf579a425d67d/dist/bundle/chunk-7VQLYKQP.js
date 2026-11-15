import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  assertConcreteRepoFileArg
} from "./chunk-ANZCHQB5.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  resolveFileArg,
  runCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  changeSegments,
  chunkSignature,
  ensureChangelist,
  findOpenedFile,
  isValidPendingClName,
  mutatePending,
  pruneEmptyNamedChangelists,
  readHeadWorktreeForm
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError,
  invalidPendingClName
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/chunk.ts
import path from "node:path";
function registerChunk(globals) {
  return async (spec, cmdOpts) => {
    return runCommand("chunk", globals, async (ctx) => {
      const target = cmdOpts.c;
      const unassign = !!cmdOpts.d;
      if (!spec) {
        throw new SodaError({ sdMessage: "Usage: chunk -c <cl> <file>:<start>-<end>  |  chunk -d <file>:<start>-<end>" });
      }
      if (!unassign) {
        if (!target) {
          throw new SodaError({ sdMessage: "Usage: chunk -c <cl> <file>:<startLine>-<endLine>" });
        }
        if (!isValidPendingClName(target)) {
          throw invalidPendingClName(target);
        }
        if (target === DEFAULT_CL) {
          throw new SodaError({
            sdMessage: "soda: assign chunks to a named changelist; unassigned chunks already belong to default."
          });
        }
      }
      const m = /^(.*):(\d+)-(\d+)$/.exec(spec);
      if (!m) {
        throw new SodaError({ sdMessage: `soda: expected <file>:<startLine>-<endLine>, got "${spec}".` });
      }
      const fileArg = m[1];
      assertConcreteRepoFileArg("chunk", fileArg);
      const startLine = parseInt(m[2], 10);
      const endLine = parseInt(m[3], 10);
      if (startLine < 1 || endLine < startLine) {
        throw new SodaError({ sdMessage: `soda: invalid line range ${startLine}-${endLine}.` });
      }
      const abs = resolveFileArg(fileArg, ctx);
      const depot = toDepotPath(abs, ctx);
      const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
      if (!fs.existsSync(abs)) {
        throw new SodaError({ sdMessage: `soda: ${fileArg} does not exist.` });
      }
      const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
      if (headBytes === null) {
        throw new SodaError({
          sdMessage: `soda: ${fileArg} has no HEAD version; chunk assignment needs an existing text file.`
        });
      }
      const workBytes = fs.readFileSync(abs);
      const lo = startLine - 1;
      const hi = endLine;
      const selected = changeSegments(headBytes, workBytes).filter((s) => {
        const segLo = s.workStart;
        const segHi = s.workStart + Math.max(s.newLines.length, 1);
        return segLo < hi && lo < segHi;
      });
      if (selected.length === 0) {
        throw new SodaError({
          sdMessage: `soda: no changed lines in ${fileArg} within ${startLine}-${endLine}.`
        });
      }
      if (unassign) {
        return unassignChunks(ctx, depot, selected, workBytes);
      }
      const assignments = selected.map((s) => ({
        headStart: s.headStart,
        headLines: s.headLines.length,
        cl: target,
        sig: chunkSignature(s.headLines, s.newLines)
      }));
      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
        const ownership = state.chunkOwnership ?? {};
        const existing = ownership[depot] ?? [];
        const keep = existing.filter(
          (a) => !assignments.some((na) => na.headStart === a.headStart && na.headLines === a.headLines)
        );
        ownership[depot] = [...keep, ...assignments];
        state.chunkOwnership = ownership;
        ensureChangelist(state, target);
        const alreadyInTarget = state.changelists[target].files.some((f) => f.depotPath === depot);
        if (!alreadyInTarget) {
          const found = findOpenedFile(state, abs);
          state.changelists[target].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "edit",
            type: found?.file.type ?? "text",
            haveRev: found?.file.haveRev ?? "head",
            openedAt: (/* @__PURE__ */ new Date()).toISOString(),
            auto: false
          });
          state.changelists[target].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
        }
      });
      const rs = new ResultSet("chunk");
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(depot) },
          { tag: "cl", value: target },
          { tag: "chunkCount", value: selected.length }
        ],
        `${depotToRepoRel(depot)} - ${selected.length} chunk(s) assigned to change ${target}.`
      );
      return rs;
    });
  };
}
async function unassignChunks(ctx, depot, selected, _workBytes) {
  let removed = 0;
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership;
    if (!ownership?.[depot]) {
      return;
    }
    const matches = (a) => selected.some(
      (s) => a.headStart === s.headStart && a.headLines === s.headLines.length || a.sig !== void 0 && a.sig === chunkSignature(s.headLines, s.newLines)
    );
    const affectedCls = new Set(ownership[depot].filter(matches).map((a) => a.cl));
    const remaining = ownership[depot].filter((a) => !matches(a));
    removed = ownership[depot].length - remaining.length;
    if (remaining.length > 0) {
      ownership[depot] = remaining;
    } else {
      delete ownership[depot];
    }
    for (const cl of affectedCls) {
      const stillOwns = ownership[depot]?.some((a) => a.cl === cl);
      if (!stillOwns && state.changelists[cl]) {
        state.changelists[cl].files = state.changelists[cl].files.filter((f) => f.depotPath !== depot);
        state.changelists[cl].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      }
    }
    pruneEmptyNamedChangelists(state);
  });
  const rs = new ResultSet("chunk");
  rs.addRecord(
    [
      { tag: "path", value: depotToRepoRel(depot) },
      { tag: "action", value: "unassigned" },
      { tag: "chunkCount", value: removed }
    ],
    `${depotToRepoRel(depot)} - ${removed} chunk(s) returned to default.`
  );
  return rs;
}
export {
  registerChunk
};
