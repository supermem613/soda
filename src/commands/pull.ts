import { runCommand } from "../runtime.js";
import { createProgressRenderer } from "../cli/progress.js";
import { productionHost, ExitSignal, type PlatformHost } from "../platform/host.js";
import { buildLifecycleEnvelopeFromBase, runReconcile, shouldIncludeLifecycleHookEnvelope } from "./reconcileShared.js";
import type { SdGlobalOpts } from "../domain/types.js";
import type { LifecycleHookEntry } from "../git/lifecycleHooks.js";
import { ensureTestGitBareRepositoryConfig } from "../platform/proc.js";

/**
 * sd pull [-r <remote>] [-n] [-f] — reconcile the current branch inbound.
 *
 * Fetches the upstream, unions append-only and disjoint-path divergence, and
 * fast-forwards the working tree and local branch to the reconciled tip. Never
 * pushes: this is the inbound half of `sd sync`. When local commits are ahead
 * of the upstream, pull reports it and leaves them for `sd push` (or `sd sync`)
 * to publish.
 *
 * The append-union is the reason pull exists. eidos and agent per-turn change
 * logs are append-only stores; git's default working-tree merge treats two
 * concurrent appends as a conflict and stalls. Tree-level union dissolves that
 * friction without ever entering a working-tree merge.
 *
 *   -r  remote name (default origin).
 *   -n  preview. Reports behind/ahead counts without mutating anything.
 *   -f  force. Discards conflicting local working-tree changes.
 *   --fetch-only  fetch remote-tracking refs and stop. HEAD, the working tree,
 *       and streams are left untouched; nothing is published. This is the
 *       structured substitute for a bare `git fetch`.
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

export function registerPull(globals: SdGlobalOpts) {
  return async (branch: string | undefined, cmdOpts: { r?: string; n?: boolean; f?: boolean; fetchOnly?: boolean; noHooks?: boolean }) => {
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
          hookEntries,
        };

        if (cmdOpts.n || cmdOpts.fetchOnly) {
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

    (previousHost ?? productionHost).out(buildLifecycleEnvelopeFromBase("pull", capture.output(), hookEntries, globals.workingDir));
  };
}
