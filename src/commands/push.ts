import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readHeadDirect } from "../git/head.js";
import { originUrl, revParse, revListCount, countCommits } from "../git/plumbing.js";
import { pushFf, pushFailedMessage, fetchUpstream } from "../git/divergence.js";
import type { SdContext } from "../context.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd push [-r <remote>] [-n] — publish the current branch with a plain
 * fast-forward push.
 *
 * This is the publish half of `sd sync`. It does not fetch or reconcile: it
 * just pushes the local tip. A non-fast-forward rejection means the upstream
 * advanced, so push fails loudly and tells the user to run `sd pull` (to keep
 * local commits) or `sd sync` (to reconcile and publish in one step) first.
 * Every other push failure surfaces git's real stderr rather than retrying.
 *
 *   -r  remote name (default origin).
 *   -n  preview. Reports how many commits would be pushed without pushing.
 */
export function registerPush(globals: SdGlobalOpts) {
  return async (cmdOpts: { r?: string; n?: boolean }) => {
    return runCommand("push", globals, async (ctx) => {
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.ref) {
        throw new SodaError({
          sdMessage: "soda: cannot push on detached HEAD.",
          hint: "Check out a branch with 'sd switch <branch>' first.",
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

      const ours = revParse("HEAD", ctx.repoRoot);
      if (!ours) {
        throw new SodaError({ sdMessage: `soda: branch ${branch} has no commits to push.` });
      }

      if (cmdOpts.n) {
        return previewPush(ctx, branch, remote, ours);
      }

      const pr = pushFf(remote, ours, branch, ctx.repoRoot);
      if (pr.kind === "retry") {
        throw new SodaError({
          sdMessage: `soda: push to ${remote}/${branch} was rejected: the remote has advanced.`,
          hint: "Run sd pull (to keep your commits) or sd sync (to reconcile and publish) first.",
        });
      }
      if (pr.kind !== "ok") {
        throw new SodaError({ sdMessage: pushFailedMessage("push", remote, branch, pr.stderr) });
      }

      const rs = new ResultSet("push");
      rs.addRecord(
        [
          { tag: "status", value: "published" },
          { tag: "branch", value: branch },
          { tag: "remote", value: remote },
          { tag: "upstream", value: `${remote}/${branch}` },
          { tag: "commit", value: ours },
        ],
        `Pushed ${branch} to ${remote}/${branch} at ${ours}.`,
      );
      return rs;
    });
  };
}

function previewPush(ctx: SdContext, branch: string, remote: string, ours: string): ResultSet {
  const upstreamLabel = `${remote}/${branch}`;
  const rs = new ResultSet("push");
  const fr = fetchUpstream(remote, branch, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd push: git fetch ${remote} ${branch} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  if (fr.kind === "missing") {
    const ahead = countCommits("HEAD", ctx.repoRoot);
    rs.addRecord(
      [{ tag: "status", value: "preview" }, { tag: "branch", value: branch }, { tag: "ahead", value: ahead }],
      `${upstreamLabel} does not exist yet; sd push would publish ${branch} (${ahead} commit(s)).`,
    );
    return rs;
  }
  const theirs = fr.tip;
  const ahead = theirs ? revListCount(theirs, ours, ctx.repoRoot) : 0;
  const behind = theirs ? revListCount(ours, theirs, ctx.repoRoot) : 0;
  const text =
    behind > 0
      ? `${upstreamLabel} has advanced by ${behind} commit(s); sd push would be rejected. Run sd pull or sd sync first.`
      : ahead > 0
        ? `sd push would publish ${ahead} commit(s) to ${upstreamLabel}.`
        : `${branch} is already published to ${upstreamLabel}.`;
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      { tag: "ahead", value: ahead },
      { tag: "behind", value: behind },
    ],
    text,
  );
  return rs;
}
