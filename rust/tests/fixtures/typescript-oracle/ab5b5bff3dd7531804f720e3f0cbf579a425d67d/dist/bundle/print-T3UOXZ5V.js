import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  expandTrackedPathsAt
} from "./chunk-RU7DOJJ5.js";
import "./chunk-ANZCHQB5.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  repoRelative,
  resolveFileArg,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  catBlob,
  lookupBlobAt,
  resolveRev,
  splitPathRev
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/print.ts
function registerPrint(globals) {
  return async (files, cmdOpts) => {
    return runReadCommand("print", globals, async (ctx) => {
      const rs = new ResultSet("print");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        throw new SodaError({ sdMessage: "soda: HEAD is unborn." });
      }
      for (const f of files) {
        const { path: pathPart, rev } = splitPathRev(f);
        const ref = rev ? resolveRev(rev, ctx.repoRoot) : head.sha;
        if (!ref) {
          throw new SodaError({ sdMessage: `soda: cannot resolve revision @${rev}` });
        }
        const matches = expandTrackedPathsAt(pathPart, ref, ctx);
        const rels = matches.length > 0 ? matches : [repoRelative(resolveFileArg(pathPart, ctx), ctx)];
        for (const rel of rels) {
          const depot = `//depot/${rel}`;
          const blob = lookupBlobAt(ref, rel, ctx.repoRoot);
          if (!blob) {
            const at = rev ? `@${rev}` : "";
            rs.addRecord(
              [{ tag: "error", value: `${depot}${at} - no such file in depot` }],
              `${depot}${at} - no such file in depot`
            );
            continue;
          }
          const content = catBlob(blob, ctx.repoRoot).toString("utf8");
          const revLabel = rev ?? "head";
          const header = cmdOpts.q ? "" : `${depot}#${revLabel} - ${blob.substring(0, 7)}
`;
          rs.addRecord([{ tag: "path", value: depotToRepoRel(depot) }, { tag: "content", value: content }], header + content);
        }
      }
      return rs;
    });
  };
}
export {
  registerPrint
};
