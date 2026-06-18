import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readHeadDirect } from "../git/head.js";
import { originUrl } from "../git/plumbing.js";
import { mutateState } from "../sidecar/pending.js";
import { scratchIndexPath, ensureRepoLayout, repoDir } from "../sidecar/paths.js";
import { withLock } from "../sidecar/locks.js";
import { resolveBranch, ResolveError, type ResolveOutcome } from "../git/divergence.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd resolve [-r <remote>] — reconcile the current branch with its upstream.
 *
 * Fetches the remote, combines non-overlapping work (append-only files are
 * unioned, disjoint-path edits are merged), and advances both the remote and
 * local branch with a fast-forward compare-and-swap, retrying under
 * contention. Aborts and changes nothing when both sides edited the same
 * non-append region.
 *
 * The repo lock serializes resolves within one clone so concurrent processes
 * never share the scratch index. Cross-clone contention is handled by the
 * fast-forward push compare-and-swap and the retry loop.
 *
 * Refs only. The working tree and .git/index are never touched; run `sd sync`
 * to refresh the workspace to the reconciled tip.
 */
export function registerResolve(globals: SdGlobalOpts) {
  return async (cmdOpts: { r?: string }) => {
    return runCommand("resolve", globals, async (ctx) => {
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.ref) {
        throw new SodaError({
          sdMessage: "soda: cannot resolve on detached HEAD.",
          hint: "Check out a branch with 'git switch <branch>' first.",
        });
      }
      const branch = head.ref.replace(/^refs\/heads\//, "");
      const remote = cmdOpts.r ?? "origin";

      if (remote === "origin" && !originUrl(ctx.repoRoot)) {
        throw new SodaError({
          sdMessage: "soda: no remote 'origin' configured.",
          hint: "Add a remote, or pass -r <remote> to name one.",
        });
      }

      const result = await withLock(repoDir(ctx.repoId), async () => {
        ensureRepoLayout(ctx.repoId, ctx.wtName);
        const idxPath = scratchIndexPath(ctx.repoId, ctx.wtName);
        if (fs.existsSync(idxPath)) {
          fs.rmSync(idxPath, { force: true });
        }
        try {
          return await resolveBranch({
            repoRoot: ctx.repoRoot,
            branch,
            remote,
            fetch: true,
            scratchIndex: idxPath,
          });
        } catch (err) {
          throw mapResolveError(err);
        }
      });

      // Keep the drift detector aligned with the advanced branch ref so the
      // next sd invocation does not flag this resolve as external drift.
      await mutateState(ctx.repoId, ctx.wtName, (s) => {
        s.lastKnownHEAD = result.newSha;
        s.lastReconcileAt = new Date().toISOString();
      });

      return buildResult(result);
    });
  };
}

function mapResolveError(err: unknown): unknown {
  if (!(err instanceof ResolveError)) {
    return err;
  }
  switch (err.code) {
    case "conflict": {
      const list = err.paths.map((p) => `\n\t${p} - changed on both sides`).join("");
      return new SodaError({
        sdMessage: `soda: cannot resolve; ${err.paths.length} path(s) conflict.${list}`,
        hint: "Reconcile these files by hand, commit, then run sd resolve again.",
      });
    }
    case "fetch-failed":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Check the remote name and network connectivity.",
      });
    case "push-failed":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Check push permissions for the remote.",
      });
    case "unrelated-histories":
      return new SodaError({ sdMessage: `soda: ${err.message}` });
    case "no-upstream":
      return new SodaError({ sdMessage: `soda: ${err.message}` });
    case "exhausted":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "The upstream is changing rapidly. Run sd resolve again.",
      });
    default:
      return new SodaError({ sdMessage: `soda: ${err.message}` });
  }
}

function buildResult(r: ResolveOutcome): ResultSet {
  const rs = new ResultSet("resolve");
  const combined = r.oursOnlyPaths.length + r.theirsOnlyPaths.length;
  rs.addRecord(
    [
      { tag: "status", value: r.status },
      { tag: "branch", value: r.branch },
      { tag: "remote", value: r.remote },
      { tag: "upstream", value: r.upstreamLabel },
      { tag: "commit", value: r.newSha },
      { tag: "pushed", value: r.pushed },
      { tag: "attempts", value: r.attempts },
      { tag: "unioned", value: r.unionedPaths.length },
      { tag: "combined", value: combined },
    ],
    renderText(r, combined),
  );
  return rs;
}

function renderText(r: ResolveOutcome, combined: number): string {
  switch (r.status) {
    case "up-to-date":
      return `${r.branch} is up to date with ${r.upstreamLabel}.`;
    case "fast-forward":
      return `Fast-forwarded ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.\nRun sd sync to refresh the workspace.`;
    case "published":
      return `Published ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "already-ahead":
      return `Pushed ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "reconciled":
      return (
        `Resolved ${r.branch} with ${r.upstreamLabel}.\n` +
        `Unioned ${r.unionedPaths.length} file(s); combined ${combined} file(s) in ${r.attempts} attempt(s).\n` +
        `${r.branch} now at ${r.newSha} (pushed).\n` +
        `Run sd sync to refresh the workspace.`
      );
    default:
      return `${r.branch}: ${r.status}.`;
  }
}
