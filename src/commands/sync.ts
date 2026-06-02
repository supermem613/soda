import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import { readPending } from "../sidecar/pending.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd sync [files...] — fast-forward update from the current branch's
 * upstream.
 *
 * MVP: refuse if there are opened files. Always fast-forward only — never
 * merges or rebases. Calls `git fetch` then `git merge --ff-only @{u}`.
 *
 * -n previews (lists what would change) without applying.
 * -f forces overwrite of local non-opened changes (uses `git reset --hard
 *    FETCH_HEAD` after fetch — destructive; explicit only).
 */
export function registerSync(globals: SdGlobalOpts) {
  return async (_files: string[], cmdOpts: { f?: boolean; n?: boolean }) => {
    return runCommand("sync", globals, async (ctx) => {
      const rs = new ResultSet("sync");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.ref) {
        throw new SodaError({ sdMessage: "soda: sync requires a branch checkout (detached HEAD)." });
      }
      const pending = readPending(ctx.repoId, ctx.wtName);
      const openedTotal = Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
      if (openedTotal > 0 && !cmdOpts.f) {
        throw new SodaError({
          sdMessage: "soda: cannot sync with opened files. Run 'sd revert' first, or pass -f to force.",
        });
      }

      const fetch = git(["fetch", "--quiet"], { cwd: ctx.repoRoot });
      if (fetch.status !== 0) {
        throw new SodaError({ sdMessage: `soda: git fetch failed: ${fetch.stderr.trim()}` });
      }

      if (cmdOpts.n) {
        const log = git(["log", "--oneline", "HEAD..@{u}"], { cwd: ctx.repoRoot });
        rs.addRecord([{ tag: "preview", value: log.stdout }], log.stdout || "(already up to date)");
        return rs;
      }

      const merge = cmdOpts.f
        ? git(["reset", "--hard", "@{u}"], { cwd: ctx.repoRoot })
        : git(["merge", "--ff-only", "@{u}"], { cwd: ctx.repoRoot });
      if (merge.status !== 0) {
        throw new SodaError({
          sdMessage: `soda: sync failed (non-fast-forward). Run 'git pull --rebase' interactively, or pass -f. Detail: ${merge.stderr.trim()}`,
        });
      }
      rs.addRecord([{ tag: "result", value: "ok" }], merge.stdout.trim() || "Sync completed.");
      return rs;
    });
  };
}
