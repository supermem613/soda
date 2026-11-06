import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  assertConcreteRepoFileArg
} from "./chunk-ANZCHQB5.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  previewAutoDiscoveredPending,
  repoRelative,
  resolveFileArg,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  findOpenedFile,
  hashObjectForPathNoWrite,
  lookupBlobAt,
  materializeWithOwnership,
  normalizePath,
  readHeadWorktreeForm,
  readPending
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/materialize.ts
var MATERIALIZE_SCHEMA_VERSION = 2;
function registerMaterialize(globals) {
  return async (file, cmdOpts) => {
    return runReadCommand("materialize", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      const pending = previewAutoDiscoveredPending(
        readPending(ctx.workspaceDir, ctx.wtName),
        ctx.repoRoot,
        void 0,
        void 0,
        { persistExplicitRebase: false }
      ).pending;
      const ch = pending.changelists[cl];
      if (!ch) {
        throw new SodaError({
          sdMessage: `soda: changelist ${cl} is unknown.`,
          hint: "Run 'sd opened' to list pending changelists and their files."
        });
      }
      assertConcreteRepoFileArg("materialize", file);
      const abs = resolveFileArg(file, ctx);
      const normalized = normalizePath(abs);
      const opened = ch.files.find((f) => normalizePath(f.workspacePath) === normalized);
      if (!opened) {
        const elsewhere = findOpenedFile(pending, abs);
        const shown = depotToRepoRel(elsewhere ? elsewhere.file.depotPath : abs);
        throw new SodaError({
          sdMessage: elsewhere ? `soda: ${shown} is not opened in change ${cl}.` : `soda: ${shown} is not opened.`,
          hint: "Run 'sd opened' to see which changelist owns the file."
        });
      }
      const depot = opened.depotPath;
      const rel = repoRelative(opened.workspacePath, ctx);
      const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
      const baseSha = lookupBlobAt("HEAD", rel, ctx.repoRoot);
      const postBytes = opened.action === "delete" ? null : clOwnedPostImage(opened, depot, cl, headBytes, pending);
      const baseStr = headBytes !== null ? decodeUtf8Strict(headBytes) : null;
      const postStr = postBytes !== null ? decodeUtf8Strict(postBytes) : null;
      const undecodable = headBytes !== null && baseStr === null || postBytes !== null && postStr === null;
      const binary = opened.type === "binary" || undecodable;
      const rs = new ResultSet("materialize");
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(depot) },
          { tag: "cl", value: cl },
          { tag: "action", value: opened.action },
          { tag: "type", value: opened.type },
          { tag: "binary", value: binary },
          { tag: "schemaVersion", value: MATERIALIZE_SCHEMA_VERSION },
          { tag: "base", value: binary ? null : baseStr },
          { tag: "post", value: binary ? null : postStr },
          { tag: "baseSize", value: headBytes !== null ? headBytes.length : null },
          { tag: "postSize", value: postBytes !== null ? postBytes.length : null },
          { tag: "baseSha", value: baseSha },
          { tag: "postSha", value: postBytes !== null ? hashObjectForPathNoWrite(postBytes, ctx.repoRoot, rel) : null }
        ],
        `${depotToRepoRel(depot)} @ ${cl} (${opened.action})`
      );
      return rs;
    });
  };
}
function decodeUtf8Strict(buf) {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(buf);
  } catch {
    return null;
  }
}
function clOwnedPostImage(opened, depot, cl, headBytes, pending) {
  if (!fs.existsSync(opened.workspacePath)) {
    throw new SodaError({
      sdMessage: `soda: ${depotToRepoRel(depot)} is opened for ${opened.action} but missing from the worktree.`,
      hint: "Restore the file or revert the change before requesting its materialized content."
    });
  }
  const workBytes = fs.readFileSync(opened.workspacePath);
  const assignments = pending.chunkOwnership?.[depot] ?? [];
  if (assignments.length > 0 && headBytes !== null) {
    return materializeWithOwnership(headBytes, workBytes, assignments, cl, DEFAULT_CL);
  }
  return workBytes;
}
export {
  registerMaterialize
};
