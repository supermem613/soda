import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { resolveRev } from "../git/revspec.js";
import { mutateState, readPending } from "../workspace/pending.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { guardedMutation, assertNoCarryJournal } from "../workspace/carryJournal.js";
import { revParse } from "../git/plumbing.js";
import type { SdContext } from "../context.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd goto <rev> — move the whole workspace to a point in history. HEAD detaches
 * onto the resolved commit, the way `git checkout <commit>` would. This is the
 * navigation half of the old overloaded `sd sync @<rev>`; it pairs with the
 * `sd log` smartlog for finding the target.
 *
 *   sd goto <rev>         check out the commit, detaching HEAD.
 *   sd goto @<date>       the commit at or before YYYY/MM/DD on the current
 *                         branch.
 *   sd goto -n <rev>      preview only; nothing moves.
 *   sd goto -f <rev>      move even with opened files (their edits are carried
 *                         or refused by git exactly as `git checkout` decides).
 */
export function registerGoto(globals: SdGlobalOpts) {
  return async (rev: string, cmdOpts: { n?: boolean; f?: boolean }) => {
    return runCommand("goto", globals, async (ctx) => {
      const token = rev.startsWith("@") ? rev.slice(1) : rev;
      const sha = resolveRev(token, ctx.repoRoot);
      if (!sha) {
        throw new SodaError({ sdMessage: `soda: cannot resolve revision ${rev}.` });
      }

      const rs = new ResultSet("goto");
      if (cmdOpts.n) {
        rs.addRecord(
          [{ tag: "status", value: "preview" }, { tag: "rev", value: token }, { tag: "commit", value: sha }],
          `would move the workspace to ${sha} (${token}); HEAD would detach.`,
        );
        return rs;
      }

      // An interrupted pull's carried work must be recovered before anything
      // else, so surface it ahead of the stream-position and opened-file checks.
      // The guarded mutation below re-checks under the carry guard to close the
      // race; this is the fast-fail for precedence and UX.
      assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "moving the workspace");

      // goto detaches HEAD onto an arbitrary commit. On a named stream HEAD is
      // already detached at the stream tip; moving it elsewhere would break the
      // "HEAD == stream tip" invariant and desync submit. Refuse and tell the
      // user to leave the stream first, mirroring how time-travel never worked
      // on a stream under the old `sd sync @<rev>`.
      const stream = currentStream(readStreams(ctx.workspaceDir), ctx.wtName);
      if (stream !== DEFAULT_STREAM) {
        throw new SodaError({
          sdMessage: `soda: cannot goto a revision while on stream ${stream}.`,
          hint: `Switch off the stream first: 'sd stream ${DEFAULT_STREAM}'.`,
        });
      }

      if (!cmdOpts.f && countOpened(ctx) > 0) {
        throw new SodaError({
          sdMessage: "soda: cannot goto a revision with opened files.",
          hint: "Run 'sd revert' first, or pass -f.",
        });
      }

      // An interrupted pull left carried work not yet recorded. goto detaches
      // HEAD, after which runReconcile matches neither recovery path and the
      // journal is stranded. Hold the carry guard across the move so a concurrent
      // pull cannot write the journal between the check and the checkout.
      await guardedMutation(ctx.workspaceDir, ctx.wtName, "moving the workspace", async () => {
        const co = git(["checkout", sha], { cwd: ctx.repoRoot });
        if (co.status !== 0) {
          throw new SodaError({ sdMessage: `soda: failed to goto ${rev}: ${co.stderr.trim()}` });
        }
        // goto intentionally moved HEAD; record it so the next command's D8 drift
        // check does not flag this as an external rewrite.
        const movedTo = revParse("HEAD", ctx.repoRoot);
        await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
          s.lastKnownHEAD = movedTo;
          s.lastReconcileAt = new Date().toISOString();
        });
      });
      rs.addRecord(
        [{ tag: "status", value: "moved" }, { tag: "rev", value: token }, { tag: "commit", value: sha }],
        `Moved the workspace to ${sha} (${token}); HEAD is now detached.`,
      );
      return rs;
    });
  };
}

function countOpened(ctx: SdContext): number {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  return Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
}
