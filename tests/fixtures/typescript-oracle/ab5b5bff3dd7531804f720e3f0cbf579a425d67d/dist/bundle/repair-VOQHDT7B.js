import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  executeDefaultStreamRepair,
  previewDefaultStreamRepair
} from "./chunk-QBFXJRAR.js";
import "./chunk-XRVT4HUR.js";
import "./chunk-OJDWYB2N.js";
import "./chunk-XDN6JO7E.js";
import "./chunk-AYY57MDC.js";
import "./chunk-CIQZB5VU.js";
import "./chunk-XKYPAPXZ.js";
import "./chunk-M3UCV6DB.js";
import "./chunk-B5K2X74M.js";
import "./chunk-LALMPOE7.js";
import {
  runCommand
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

// src/commands/repair.ts
function registerRepair(globals) {
  return async (_branch, cmdOpts) => {
    return runCommand("repair", globals, async (ctx) => {
      if (cmdOpts.preview) {
        return previewDefaultStreamRepair(ctx, { publish: !!cmdOpts.publish, preview: true, label: "repair" });
      }
      return executeDefaultStreamRepair(ctx, { publish: !!cmdOpts.publish, preview: false, label: "repair" });
    });
  };
}
export {
  registerRepair
};
