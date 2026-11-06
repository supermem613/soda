import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  abortMerge
} from "./chunk-ZU5BY7CB.js";
import {
  reactivateSidequestFinishAfterAbort,
  sidequestNameForTransaction
} from "./chunk-HSZNSIYA.js";
import "./chunk-IELYTNOY.js";
import "./chunk-KXGLHKM5.js";
import "./chunk-FUS2ZEMR.js";
import "./chunk-QBFXJRAR.js";
import "./chunk-XRVT4HUR.js";
import "./chunk-OJDWYB2N.js";
import "./chunk-XDN6JO7E.js";
import "./chunk-ANZCHQB5.js";
import "./chunk-AYY57MDC.js";
import "./chunk-CIQZB5VU.js";
import {
  readMergeTransaction
} from "./chunk-XKYPAPXZ.js";
import "./chunk-M3UCV6DB.js";
import "./chunk-B5K2X74M.js";
import "./chunk-LALMPOE7.js";
import {
  runCommand,
  withCarryGuard
} from "./chunk-IPXSZ7BA.js";
import "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/abort.ts
function registerAbort(globals) {
  return async () => {
    return runCommand("abort", globals, async (ctx) => {
      const txn = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
      const result = await withCarryGuard(ctx.workspaceDir, ctx.wtName, () => abortMerge(ctx, "abort"));
      if (txn?.origin === "sidequest-finish") {
        await reactivateSidequestFinishAfterAbort(ctx, sidequestNameForTransaction(ctx, txn, "finishing"));
      }
      return result;
    });
  };
}
export {
  registerAbort
};
