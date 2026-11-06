import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  applyResolution
} from "./chunk-G4T32X7H.js";
import "./chunk-OJDWYB2N.js";
import "./chunk-XDN6JO7E.js";
import {
  assertConcreteRepoFileArg
} from "./chunk-ANZCHQB5.js";
import "./chunk-M3UCV6DB.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  assertNoCarryJournal,
  repoRelative,
  resolveFileArg,
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  withLock
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/resolve.ts
function registerResolve(globals) {
  return async (file, cmdOpts = {}) => {
    return runCommand("resolve", globals, async (ctx) => {
      assertConcreteRepoFileArg("resolve", file);
      const repoRel = repoRelative(resolveFileArg(file, ctx), ctx);
      const roleAccept = acceptFromRoleFlags(cmdOpts);
      const accept = cmdOpts.accept ?? roleAccept;
      if (cmdOpts.chunk !== void 0 && accept === void 0) {
        throw new SodaError({
          sdMessage: "soda: -c requires -a <ref>.",
          hint: "Run 'sd conflicts -c' for chunk ids and side refs, then 'sd resolve <file> -c <id> -u|-i|-b'."
        });
      }
      await withLock(ctx.workspaceDir, async () => {
        assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
        if (cmdOpts.chunk !== void 0) {
          applyResolution(ctx, { kind: "take-chunk-ref", path: repoRel, chunkId: cmdOpts.chunk, ref: accept });
        } else if (accept !== void 0) {
          applyResolution(ctx, { kind: "take-ref", path: repoRel, ref: accept });
        } else {
          applyResolution(ctx, { kind: "take-worktree", path: repoRel });
        }
      });
      const rs = new ResultSet("resolve");
      rs.addRecord(
        [
          { tag: "status", value: "resolved" },
          { tag: "path", value: repoRel },
          ...cmdOpts.chunk !== void 0 ? [{ tag: "chunk", value: cmdOpts.chunk }] : [],
          ...accept !== void 0 ? [{ tag: "accepted", value: accept }] : []
        ],
        `Resolved ${repoRel}.`
      );
      return rs;
    });
  };
}
function acceptFromRoleFlags(cmdOpts) {
  const roles = [
    cmdOpts.current ? "current" : null,
    cmdOpts.incoming ? "incoming" : null,
    cmdOpts.base ? "base" : null
  ].filter((x) => x !== null);
  if (roles.length > 1) {
    throw new SodaError({ sdMessage: `soda: choose exactly one conflict role, not ${roles.join(", ")}.` });
  }
  return roles[0];
}
export {
  registerResolve
};
