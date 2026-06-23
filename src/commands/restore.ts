import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, repoRelative, runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { resolveRev, splitPathRev } from "../git/revspec.js";
import { findOpenedFile, readPending } from "../workspace/pending.js";
import { SodaError } from "../errors.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd restore <path>@<rev> — rewind a single file to a past revision in the
 * worktree without moving HEAD. This is the file time-travel half of the old
 * overloaded `sd sync <path>@<rev>`.
 *
 *   sd restore <path>@<rev>   write <path> at <rev> into the worktree.
 *   sd restore <path>@<date>  the file as of YYYY/MM/DD on the current branch.
 *   sd restore -n <path>@<rev> preview only.
 *   sd restore -f <path>@<rev> overwrite the file even when it is opened.
 */
export function registerRestore(globals: SdGlobalOpts) {
  return async (spec: string, cmdOpts: { n?: boolean; f?: boolean }) => {
    return runCommand("restore", globals, async (ctx) => {
      const { path: rawPath, rev } = splitPathRev(spec);
      if (!rev) {
        throw new SodaError({
          sdMessage: `soda: restore needs a revision: <path>@<rev>.`,
          hint: "For example: sd restore src/main.ts@1a2b3c4",
        });
      }
      if (!rawPath) {
        throw new SodaError({ sdMessage: `soda: restore needs a path: <path>@<rev>.` });
      }

      const sha = resolveRev(rev, ctx.repoRoot);
      if (!sha) {
        throw new SodaError({ sdMessage: `soda: cannot resolve revision @${rev}.` });
      }

      const abs = resolveFileArg(rawPath, ctx);
      const rel = repoRelative(abs, ctx);

      const rs = new ResultSet("restore");
      if (cmdOpts.n) {
        rs.addRecord(
          [{ tag: "status", value: "preview" }, { tag: "path", value: rel }, { tag: "rev", value: rev }, { tag: "commit", value: sha }],
          `would restore ${rel} to ${sha} (@${rev}).`,
        );
        return rs;
      }

      if (!cmdOpts.f) {
        const pending = readPending(ctx.workspaceDir, ctx.wtName);
        if (findOpenedFile(pending, abs)) {
          throw new SodaError({
            sdMessage: `soda: ${rel} is opened.`,
            hint: "Revert it first, or pass -f.",
          });
        }
      }

      // An interrupted pull left carried work not yet recorded. restore
      // overwrites the worktree path; hold the carry guard across the checkout so
      // a concurrent pull cannot write the journal between the check and the write.
      await guardedMutation(ctx.workspaceDir, ctx.wtName, "restoring a file", async () => {
        const co = git(["checkout", sha, "--", rel], { cwd: ctx.repoRoot });
        if (co.status !== 0) {
          throw new SodaError({ sdMessage: `soda: failed to restore ${rel}@${rev}: ${co.stderr.trim()}` });
        }
      });
      rs.addRecord(
        [{ tag: "status", value: "restored" }, { tag: "path", value: rel }, { tag: "rev", value: rev }, { tag: "commit", value: sha }],
        `Restored ${rel} to ${sha} (@${rev}).`,
      );
      return rs;
    });
  };
}
