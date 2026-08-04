import { runCommand } from "../runtime.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import { ResultSet } from "../domain/ResultSet.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { createProgressRenderer } from "../cli/progress.js";
import { productionHost, ExitSignal, createCapturingHost } from "../platform/host.js";
import { buildLifecycleEnvelopeFromBase, runReconcile, shouldIncludeLifecycleHookEnvelope } from "./reconcileShared.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { readConflicts } from "../workspace/conflicts.js";
import { activeSidequestFor, publishActiveSidequestFor, remoteCommandBlockedInSidequest } from "../sidequest/active.js";
import type { LifecycleHookEntry } from "../git/lifecycleHooks.js";

/**
 * sd sync — reconcile inbound and publish in one step (pull + push).
 *
 * `sd sync` fetches the upstream, unions append-only / disjoint-path
 * divergence, fast-forwards the working tree, and publishes the reconciled tip
 * with a contention-retried compare-and-swap. This is what eidos and agents run
 * to keep a shared append-only branch converged without git's merge friction.
 * `sd pull` does the inbound half without publishing; `sd push` does the
 * publish half alone.
 *
 * sync takes NO path or revision arguments. History navigation moved off this
 * verb: use `sd rewind ...@<rev>` to materialize a tree at a commit and
 * `sd rewind <path>@<rev>` to rewind selected paths.
 *
 * Flags:
 *   -r  remote name (default origin).
 *   -n  preview. Lists what would change without applying.
 *   -f  force. Required when there are opened files.
 */

export function registerSync(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { f?: boolean; n?: boolean; r?: string; noHooks?: boolean }) => {
    const hookEntries: LifecycleHookEntry[] = [];
    // The runtime writes the journal end record from inside runCommand, so hand it
    // the same array the boundary populates rather than parsing it back out of stdout.
    globals.lifecycleHooks = hookEntries;
    if (shouldIncludeLifecycleHookEnvelope(globals.workingDir)) {
      if (cmdOpts.n) {
        hookEntries.push({
          hook: "post-merge",
          ran: false,
          exitCode: 0,
          durationMs: 0,
          outputPreview: "",
          skipped: "preview",
        });
      } else if (cmdOpts.noHooks) {
        hookEntries.push({
          hook: "post-merge",
          ran: false,
          exitCode: 0,
          durationMs: 0,
          outputPreview: "",
          skipped: "flag",
        });
      }
    }

    const previousHost = globals.host;
    const capture = createCapturingHost(previousHost ?? productionHost);
    globals.host = capture.host;
    try {
      await runCommand("sync", globals, async (ctx) => {
        // sync no longer carries the @<rev> / <path>@<rev> time-travel forms.
        // Point each removed form at its dedicated verb rather than silently
        // ignoring the argument.
        const arg = files[0];
        if (arg !== undefined) {
          if (arg.includes("@")) {
            const isPathRev = !arg.startsWith("@");
            throw new SodaError({
              sdMessage: isPathRev
                ? `soda: sd sync takes no revision arguments; use 'sd rewind ${arg}' to rewind selected paths.`
                : `soda: sd sync takes no revision arguments; use 'sd rewind ...${arg}' to materialize the tree at that revision.`,
              hint: "sd sync only reconciles and publishes the current branch.",
            });
          }
          throw new SodaError({
            sdMessage: `soda: sd sync takes no file arguments; use 'sd rewind ...@<rev>' or 'sd rewind <path>@<rev>'.`,
            hint: "sd sync only reconciles and publishes the current branch.",
          });
        }

        const streams = readStreams(ctx.workspaceDir);
        const stream = currentStream(streams, ctx.wtName);
        const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
        if (sidequest && stream !== DEFAULT_STREAM) {
          const binding = streams.streams[stream];
          const boundBranch = binding?.remoteBranch;
          if (!boundBranch) {
            throw new SodaError({
              sdMessage: `soda: stream ${stream} is not bound to a remote branch.`,
              hint: "Run 'sd push <branch>' to bind and publish the stream before running 'sd sync'.",
            });
          }

          const remote = binding.remote ?? "origin";
          if (cmdOpts.r !== undefined && cmdOpts.r !== remote) {
            throw new SodaError({
              sdMessage: `soda: sd sync via remote ${cmdOpts.r} is not authorized inside sidequest ${sidequest.name ?? "<name>"}; the stream is bound to remote ${remote}.`,
              hint: "Omit -r to use the stream's bound remote.",
            });
          }

          const reconcileOpts = {
            publish: true,
            force: !!cmdOpts.f,
            preview: !!cmdOpts.n,
            remote,
            remoteExplicit: cmdOpts.r !== undefined,
            label: "sync",
            noHooks: !!cmdOpts.noHooks,
            allowSidequestNamedStream: true,
            publishOnContinue: !cmdOpts.n,
            hookEntries,
          };

          if (cmdOpts.n) {
            return runReconcile(ctx, reconcileOpts);
          }

          const io = ctx.globals.host ?? productionHost;
          const renderer = createProgressRenderer({
            err: {
              write: (chunk: string) => {
                io.err(chunk);
                return true;
              },
            },
            isTTY: process.stderr.isTTY,
            columns: process.stderr.columns,
          });
          try {
            const pulled = await runReconcile(ctx, {
              ...reconcileOpts,
              onProgress: renderer.emit,
            });
            const hasConflicts = pulled.records.some((record) =>
              record.fields.some((field) => field.tag === "status" && field.value === "conflicted"),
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
                { tag: "tip", value: tip },
              ],
              `Synced stream ${stream} to ${remote}/${boundBranch} at ${tip}.`,
            );
            return result;
          } finally {
            renderer.done();
          }
        }
        if (sidequest) {
          throw new SodaError(remoteCommandBlockedInSidequest(sidequest, "sync"));
        }

        const head = readHeadDirect(ctx.repoRoot);
        if (!head.ref) {
          // On a named stream HEAD is detached at the stream tip. `sd sync` cannot
          // publish it, so report that reason instead of a generic detached-HEAD
          // message.
          const stream = currentStream(readStreams(ctx.workspaceDir), ctx.wtName);
          if (stream !== DEFAULT_STREAM) {
            throw new SodaError({
              sdMessage: `soda: sd sync cannot publish stream ${stream} on detached HEAD.`,
              hint: "Use 'sd pull' to rebase the stream onto the latest base, or check out a branch before running 'sd sync'.",
            });
          }
          throw new SodaError({
            sdMessage: "soda: sync requires a branch checkout (detached HEAD).",
            hint: "Check out a branch with raw git, or switch back to the default stream with 'sd stream default'.",
          });
        }

        // Bare `sd sync`: reconcile inbound and publish (pull + push). This is the
        // super-set form eidos and agents run to converge a shared append-only
        // branch without git's working-tree merge friction.
        const reconcileOpts = {
          publish: true,
          force: !!cmdOpts.f,
          preview: !!cmdOpts.n,
          remote: cmdOpts.r,
          remoteExplicit: !!cmdOpts.r,
          label: "sync",
          noHooks: !!cmdOpts.noHooks,
          hookEntries,
        };

        if (cmdOpts.n) {
          return runReconcile(ctx, reconcileOpts);
        }

        const io = ctx.globals.host ?? productionHost;
        const renderer = createProgressRenderer({
          err: {
            write: (chunk: string) => {
              io.err(chunk);
              return true;
            },
          },
          isTTY: process.stderr.isTTY,
          columns: process.stderr.columns,
        });
        try {
          return await runReconcile(ctx, {
            ...reconcileOpts,
            onProgress: renderer.emit,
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
