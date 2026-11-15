import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  assertSidequestsEnabledForRepo
} from "./chunk-IELYTNOY.js";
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
import {
  mergeTransactionExists
} from "./chunk-XKYPAPXZ.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import "./chunk-B5K2X74M.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  activeSidequestFor,
  currentStream,
  publishActiveSidequestFor,
  readStreams,
  remoteCommandBlockedInSidequest
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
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

// src/commands/sync.ts
function registerSync(globals) {
  return async (files, cmdOpts) => {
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
      await runCommand("sync", globals, async (ctx) => {
        const arg = files[0];
        if (arg !== void 0) {
          if (arg.includes("@")) {
            const isPathRev = !arg.startsWith("@");
            throw new SodaError({
              sdMessage: isPathRev ? `soda: sd sync takes no revision arguments; use 'sd rewind ${arg}' to rewind selected paths.` : `soda: sd sync takes no revision arguments; use 'sd rewind ...${arg}' to materialize the tree at that revision.`,
              hint: "sd sync only reconciles and publishes the current branch."
            });
          }
          throw new SodaError({
            sdMessage: `soda: sd sync takes no file arguments; use 'sd rewind ...@<rev>' or 'sd rewind <path>@<rev>'.`,
            hint: "sd sync only reconciles and publishes the current branch."
          });
        }
        const streams = readStreams(ctx.workspaceDir);
        const stream = currentStream(streams, ctx.wtName);
        const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
        if (sidequest) {
          assertSidequestsEnabledForRepo(ctx);
        }
        if (stream !== DEFAULT_STREAM) {
          const binding = streams.streams[stream];
          const boundBranch = binding?.remoteBranch;
          if (!boundBranch) {
            throw new SodaError({
              sdMessage: `soda: stream ${stream} is not bound to a remote branch.`,
              hint: "Run 'sd push <branch>' to bind and publish the stream before running 'sd sync'."
            });
          }
          const remote = binding.remote ?? "origin";
          if (cmdOpts.r !== void 0 && cmdOpts.r !== remote) {
            throw new SodaError({
              sdMessage: sidequest ? `soda: sd sync via remote ${cmdOpts.r} is not authorized inside sidequest ${sidequest.name ?? "<name>"}; the stream is bound to remote ${remote}.` : `soda: sd sync via remote ${cmdOpts.r} is not authorized for stream ${stream}; the stream is bound to remote ${remote}.`,
              hint: "Omit -r to use the stream's bound remote."
            });
          }
          const reconcileOpts2 = {
            publish: true,
            force: !!cmdOpts.f,
            preview: !!cmdOpts.n,
            remote,
            remoteExplicit: cmdOpts.r !== void 0,
            label: "sync",
            noHooks: !!cmdOpts.noHooks,
            allowSidequestNamedStream: true,
            publishOnContinue: !cmdOpts.n,
            hookEntries
          };
          if (cmdOpts.n) {
            return runReconcile(ctx, reconcileOpts2);
          }
          const io2 = ctx.globals.host ?? productionHost;
          const renderer2 = createProgressRenderer({
            err: {
              write: (chunk) => {
                io2.err(chunk);
                return true;
              }
            },
            isTTY: process.stderr.isTTY,
            columns: process.stderr.columns
          });
          try {
            const pulled = await runReconcile(ctx, {
              ...reconcileOpts2,
              onProgress: renderer2.emit
            });
            const hasConflicts = pulled.records.some(
              (record) => record.fields.some((field) => field.tag === "status" && field.value === "conflicted")
            ) || readConflicts(ctx.workspaceDir, ctx.wtName).conflicts.length > 0;
            if (hasConflicts || mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
              return pulled;
            }
            await publishActiveSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
            const tip = readHeadDirect(ctx.repoRoot).sha;
            const result = new ResultSet("sync");
            result.addRecord(
              [
                { tag: "status", value: "synced" },
                { tag: "stream", value: stream },
                { tag: "remote", value: remote },
                { tag: "branch", value: boundBranch },
                { tag: "tip", value: tip }
              ],
              `Synced stream ${stream} to ${remote}/${boundBranch} at ${tip}.`
            );
            return result;
          } finally {
            renderer2.done();
          }
        }
        if (sidequest) {
          throw new SodaError(remoteCommandBlockedInSidequest(sidequest, "sync"));
        }
        const head = readHeadDirect(ctx.repoRoot);
        if (!head.ref) {
          throw new SodaError({
            sdMessage: "soda: sync requires a branch checkout (detached HEAD).",
            hint: "Check out a branch with raw git, or switch back to the default stream with 'sd stream switch default'."
          });
        }
        const reconcileOpts = {
          publish: true,
          force: !!cmdOpts.f,
          preview: !!cmdOpts.n,
          remote: cmdOpts.r,
          remoteExplicit: !!cmdOpts.r,
          label: "sync",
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
    (previousHost ?? productionHost).out(buildLifecycleEnvelopeFromBase("sync", capture.output(), hookEntries, globals.workingDir));
  };
}
export {
  registerSync
};
