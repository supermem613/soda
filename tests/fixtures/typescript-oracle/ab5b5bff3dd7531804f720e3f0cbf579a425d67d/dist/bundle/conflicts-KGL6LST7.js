import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  conflictOwners
} from "./chunk-EUUHL6ZT.js";
import {
  chunksOf
} from "./chunk-XDN6JO7E.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  previewAutoDiscoveredPending,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  joinLines,
  readPending
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/conflicts.ts
function buildConflictsResult(workspaceDir, wtName, opts = {}) {
  const records = [];
  const { conflicts } = readConflicts(workspaceDir, wtName);
  const pending = opts.pending ?? readPending(workspaceDir, wtName);
  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    if (opts.chunks && opts.repoRoot !== void 0) {
      addChunkRecords(records, c, owners, opts.repoRoot);
      continue;
    }
    records.push({
      path: c.path,
      cls: owners,
      currentRef: c.currentRef?.ref ?? null,
      otherRef: c.otherRef?.ref ?? null,
      // The full three-way triple as base64 bytes (null = the side is absent), so
      // an agent can read the conflict as data instead of re-parsing worktree
      // markers. Presence is preserved by the null check.
      base: c.base,
      ours: c.ours,
      theirs: c.theirs
    });
  }
  return new StructuredResult("conflicts", records);
}
function addChunkRecords(records, c, owners, repoRoot) {
  const { chunks } = chunksOf(repoRoot, c);
  let ordinal = 0;
  for (const chunk of chunks) {
    if (chunk.kind !== "conflict") {
      continue;
    }
    const decision = c.decisions?.[chunk.id];
    const rec = {
      path: c.path,
      cls: owners,
      chunk: chunk.id,
      ordinal,
      currentRef: c.currentRef?.ref ?? null,
      otherRef: c.otherRef?.ref ?? null,
      base: sideB64(chunk.base),
      ours: sideB64(chunk.ours),
      theirs: sideB64(chunk.theirs),
      current: sideB64(chunk.ours),
      incoming: sideB64(chunk.theirs),
      advice: [
        `Inspect current, incoming, and base before resolving ${c.path}.`,
        `Resolve with: sd resolve ${c.path} -c ${chunk.id} -u|-i|-b.`
      ],
      status: decision ? "resolved" : "unresolved"
    };
    if (decision) {
      rec.accepted = decision.ref;
    }
    records.push(rec);
    ordinal++;
  }
}
function sideB64(side) {
  return side.present ? joinLines(side.lines).toString("base64") : null;
}
function registerConflicts(globals) {
  return async (cmdOpts = {}) => {
    return runReadCommand(
      "conflicts",
      globals,
      async (ctx) => buildConflictsResult(ctx.workspaceDir, ctx.wtName, {
        repoRoot: ctx.repoRoot,
        chunks: cmdOpts.chunks,
        // Read-only runners skip auto-discovery, so ownership is resolved
        // against the same overlay a mutating runner would have persisted.
        pending: previewAutoDiscoveredPending(
          readPending(ctx.workspaceDir, ctx.wtName),
          ctx.repoRoot,
          void 0,
          void 0,
          { persistExplicitRebase: false }
        ).pending
      })
    );
  };
}
export {
  buildConflictsResult,
  registerConflicts
};
