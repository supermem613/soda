import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { SodaError } from "../errors.js";
import type { SdContext } from "../context.js";
import { readHeadDirect } from "../git/head.js";
import { originUrl, revParse, revListCount, countCommits } from "../git/plumbing.js";
import { mutateState, readPending } from "../sidecar/pending.js";
import { scratchIndexPath, ensureRepoLayout } from "../sidecar/paths.js";
import { withLock } from "../sidecar/locks.js";
import {
  reconcileBranch,
  fetchUpstream,
  ReconcileError,
  type ReconcileOutcome,
} from "../git/divergence.js";

/**
 * Shared reconcile driver for `sd pull` (publish=false) and `sd sync`
 * (publish=true). Both fetch the upstream, union append-only / disjoint-path
 * divergence, and fast-forward the working tree to the reconciled tip; sync
 * additionally publishes with a compare-and-swap push, retried under
 * contention. The single difference is whether the reconciled tip is pushed.
 */

export interface ReconcileRunOpts {
  publish: boolean;
  force: boolean;
  preview: boolean;
  remote: string;
  /** Command name for messages and the ResultSet ("pull" or "sync"). */
  label: string;
}

export async function runReconcile(ctx: SdContext, opts: ReconcileRunOpts): Promise<ResultSet> {
  const { label } = opts;
  const head = readHeadDirect(ctx.repoRoot);
  if (!head.ref) {
    throw new SodaError({
      sdMessage: `soda: cannot ${label} on detached HEAD.`,
      hint: "Check out a branch with 'sd switch <branch>' first.",
    });
  }
  const branch = head.ref.replace(/^refs\/heads\//, "");
  const remote = opts.remote;

  // No remote to reconcile against: there is nothing to pull or publish, so
  // report the workspace as already current rather than erroring.
  if (remote === "origin" && !originUrl(ctx.repoRoot)) {
    return upToDate(label, branch, `${remote}/${branch}`);
  }

  if (opts.preview) {
    return previewReconcile(ctx, opts, branch, remote);
  }

  // Reconciling fast-forwards the working tree only when the branch is behind
  // or diverged. The engine calls this guard immediately before it would move
  // the working tree, so an ahead or up-to-date branch with opened files is
  // never blocked.
  const worktreeGuard = () => {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${label} with opened files. Run 'sd revert' first, or pass -f to force.`,
      });
    }
  };

  const result = await withLock(ctx.sidecarDir, async () => {
    ensureRepoLayout(ctx.sidecarDir, ctx.wtName);
    const idxPath = scratchIndexPath(ctx.sidecarDir, ctx.wtName);
    if (fs.existsSync(idxPath)) {
      fs.rmSync(idxPath, { force: true });
    }
    try {
      return await reconcileBranch({
        repoRoot: ctx.repoRoot,
        branch,
        remote,
        fetch: true,
        scratchIndex: idxPath,
        publish: opts.publish,
        force: opts.force,
        commandLabel: label,
        worktreeGuard,
      });
    } catch (err) {
      throw mapReconcileError(err, label);
    }
  });

  // Keep the drift detector aligned with the advanced branch ref so the next
  // sd invocation does not flag this reconcile as external drift.
  await mutateState(ctx.sidecarDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = result.newSha;
    s.lastReconcileAt = new Date().toISOString();
  });

  return buildResult(result, label, opts.publish);
}

function countOpened(ctx: SdContext): number {
  const pending = readPending(ctx.sidecarDir, ctx.wtName);
  return Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
}

function previewReconcile(ctx: SdContext, opts: ReconcileRunOpts, branch: string, remote: string): ResultSet {
  const upstreamLabel = `${remote}/${branch}`;
  const fr = fetchUpstream(remote, branch, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${branch} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  const ours = revParse("HEAD", ctx.repoRoot);

  // An unborn branch (no commits yet) has nothing to reconcile or publish. The
  // real engine errors with "local branch <branch> has no commits", so the
  // preview must mirror that instead of inventing a 0-commit would-publish.
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: sd ${opts.label}: local branch ${branch} has no commits.` });
  }

  // Upstream branch does not exist yet. The real path publishes ours (sync) or
  // reports we are ahead (pull); it is never up to date. Every local commit is
  // unpublished, so the whole branch is ahead.
  if (fr.kind === "missing") {
    const ahead = countCommits("HEAD", ctx.repoRoot);
    return previewRecord(opts, branch, upstreamLabel, 0, ahead, missingUpstreamText(opts, branch, upstreamLabel, ahead));
  }

  const theirs = fr.tip;
  if (!theirs || theirs === ours) {
    return upToDate(opts.label, branch, upstreamLabel);
  }
  const behind = revListCount(ours, theirs, ctx.repoRoot);
  const ahead = revListCount(theirs, ours, ctx.repoRoot);
  const parts: string[] = [];
  if (behind > 0) {
    parts.push(`would pull ${behind} commit(s) from ${upstreamLabel}`);
  }
  if (ahead > 0 && opts.publish) {
    parts.push(`would push ${ahead} commit(s) to ${upstreamLabel}`);
  } else if (ahead > 0) {
    parts.push(`${ahead} local commit(s) ahead of ${upstreamLabel}`);
  }
  const text = parts.length > 0 ? parts.join("; ") + "." : `${branch} is up to date with ${upstreamLabel}.`;
  return previewRecord(opts, branch, upstreamLabel, behind, ahead, text);
}

function previewRecord(
  opts: ReconcileRunOpts,
  branch: string,
  upstreamLabel: string,
  behind: number,
  ahead: number,
  text: string,
): ResultSet {
  const rs = new ResultSet(opts.label);
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      { tag: "behind", value: behind },
      { tag: "ahead", value: ahead },
    ],
    text,
  );
  return rs;
}

function missingUpstreamText(opts: ReconcileRunOpts, branch: string, upstreamLabel: string, ahead: number): string {
  if (opts.publish) {
    return `would publish ${branch} to ${upstreamLabel} (upstream branch does not exist yet).`;
  }
  return `${ahead} local commit(s) ahead of ${upstreamLabel} (upstream branch does not exist yet).`;
}

function upToDate(label: string, branch: string, upstreamLabel: string): ResultSet {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: "up-to-date" },
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
    ],
    `${branch} is up to date with ${upstreamLabel}.`,
  );
  return rs;
}

function mapReconcileError(err: unknown, label: string): unknown {
  if (!(err instanceof ReconcileError)) {
    return err;
  }
  switch (err.code) {
    case "conflict": {
      const list = err.paths.map((p) => `\n\t${p} - changed on both sides`).join("");
      return new SodaError({
        sdMessage: `soda: cannot ${label}; ${err.paths.length} path(s) conflict.${list}`,
        hint: "Reconcile these files by hand, commit, then run sd " + label + " again.",
      });
    }
    case "worktree-blocked":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Commit or revert your local changes, or pass -f to discard them.",
      });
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
        hint: "The upstream is changing rapidly. Run sd " + label + " again.",
      });
    default:
      return new SodaError({ sdMessage: `soda: ${err.message}` });
  }
}

function buildResult(r: ReconcileOutcome, label: string, publish: boolean): ResultSet {
  const rs = new ResultSet(label);
  const combined = r.oursOnlyPaths.length + r.theirsOnlyPaths.length;
  const fields = [
    { tag: "status", value: r.status },
    { tag: "branch", value: r.branch },
    { tag: "remote", value: r.remote },
    { tag: "upstream", value: r.upstreamLabel },
    { tag: "commit", value: r.newSha },
    // `pushed` only makes sense on the publishing path. sd pull never pushes,
    // so emitting an always-false field there is just noise.
    ...(publish ? [{ tag: "pushed", value: r.pushed }] : []),
    { tag: "worktree", value: r.worktreeUpdated },
    { tag: "attempts", value: r.attempts },
    { tag: "unioned", value: r.unionedPaths.length },
    { tag: "combined", value: combined },
  ];
  rs.addRecord(fields, renderText(r, combined));
  return rs;
}

function renderText(r: ReconcileOutcome, combined: number): string {
  switch (r.status) {
    case "up-to-date":
      return `${r.branch} is up to date with ${r.upstreamLabel}.`;
    case "fast-forward":
      return `Fast-forwarded ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "ahead":
      return `${r.branch} is ahead of ${r.upstreamLabel}. Run sd push (or sd sync) to publish.`;
    case "published":
      return `Published ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "already-ahead":
      return `Pushed ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "reconciled": {
      const tail = r.pushed
        ? `${r.branch} now at ${r.newSha} (pushed).`
        : `${r.branch} now at ${r.newSha} (local). Run sd push to publish.`;
      return (
        `Reconciled ${r.branch} with ${r.upstreamLabel}.\n` +
        `Unioned ${r.unionedPaths.length} file(s); combined ${combined} file(s) in ${r.attempts} attempt(s).\n` +
        tail
      );
    }
    default:
      return `${r.branch}: ${r.status}.`;
  }
}
