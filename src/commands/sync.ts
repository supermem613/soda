import { runCommand } from "../runtime.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { createProgressRenderer } from "../cli/progress.js";
import { productionHost, ExitSignal, type PlatformHost } from "../platform/host.js";
import { buildLifecycleEnvelopeFromBase, runReconcile, shouldIncludeLifecycleHookEnvelope } from "./reconcileShared.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { activeSidequestFor, remoteCommandBlockedInSidequest } from "../sidequest/active.js";
import type { LifecycleHookEntry } from "../git/lifecycleHooks.js";
import { ensureTestGitBareRepositoryConfig } from "../platform/proc.js";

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
function createCapturingHost(base: PlatformHost): { host: PlatformHost; output: () => string } {
  let captured = "";
  return {
    host: {
      out: (s) => {
        captured += s;
      },
      err: (s) => base.err(s),
      setExitCode: (code) => base.setExitCode(code),
      exit: (code) => {
        base.setExitCode(code);
        throw new ExitSignal(code);
      },
      homeDir: () => base.homeDir(),
      exitCode: () => base.exitCode(),
      outBackpressure: () => base.outBackpressure?.() ?? null,
    },
    output: () => captured,
  };
}

export function registerSync(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { f?: boolean; n?: boolean; r?: string; noHooks?: boolean }) => {
    const hookEntries: LifecycleHookEntry[] = [];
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
    ensureTestGitBareRepositoryConfig((previousHost ?? productionHost).homeDir());
    globals.host = capture.host;
    try {
      await runCommand("sync", globals, async (ctx) => {
        const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
        if (sidequest) {
          throw new SodaError(remoteCommandBlockedInSidequest(sidequest, "sync"));
        }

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
