import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  buildLifecycleEnvelopeFromBase,
  runReconcile,
  shouldIncludeLifecycleHookEnvelope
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
import {
  ExitSignal,
  createCapturingHost,
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/pull.ts
function registerPull(globals) {
  return async (branch, cmdOpts) => {
    const hookEntries = [];
    globals.lifecycleHooks = hookEntries;
    if (shouldIncludeLifecycleHookEnvelope(globals.workingDir)) {
      if (cmdOpts.n) {
        hookEntries.push({
          hook: "post-merge",
          ran: false,
          exitCode: 0,
          durationMs: 0,
          outputPreview: "",
          skipped: "preview"
        });
      } else if (cmdOpts.noHooks) {
        hookEntries.push({
          hook: "post-merge",
          ran: false,
          exitCode: 0,
          durationMs: 0,
          outputPreview: "",
          skipped: "flag"
        });
      }
    }
    const previousHost = globals.host;
    const capture = createCapturingHost(previousHost ?? productionHost);
    globals.host = capture.host;
    try {
      await runCommand("pull", globals, async (ctx) => {
        const reconcileOpts = {
          publish: false,
          force: !!cmdOpts.f,
          preview: !!cmdOpts.n,
          fetchOnly: !!cmdOpts.fetchOnly,
          remote: cmdOpts.r,
          remoteExplicit: !!cmdOpts.r,
          label: "pull",
          streamBranch: branch,
          noHooks: !!cmdOpts.noHooks,
          hookEntries
        };
        if (cmdOpts.n) {
          return runReconcile(ctx, reconcileOpts);
        }
        const io = ctx.globals.host ?? productionHost;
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
        try {
          return await runReconcile(ctx, {
            ...reconcileOpts,
            onProgress: renderer.emit
          });
        } finally {
          renderer.done();
        }
      });
    } catch (err) {
      if (!(err instanceof ExitSignal)) {
        throw err;
      }
    } finally {
      globals.host = previousHost;
    }
    (previousHost ?? productionHost).out(buildLifecycleEnvelopeFromBase("pull", capture.output(), hookEntries, globals.workingDir));
  };
}
export {
  registerPull
};
