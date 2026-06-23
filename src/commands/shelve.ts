import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { deleteShelf, writeShelfArchive } from "../workspace/shelves.js";
import { buildPendingArchive } from "../pack/pending.js";
import { withLock } from "../workspace/locks.js";
import { SodaError } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd shelve [-c <cl>] [-d] — back a pending CL up to a workspace DPK.
 *
 * Without -d: pack all opened files in the CL into
 * ~/.sd/repos/<id>/shelves/<cl>.dpk. Non-destructive: the working tree and the
 * pending CL are untouched, so shelve is a safety snapshot the user can restore
 * later with `sd unshelve`. soda never writes to git stash.
 * With -d: delete the shelf DPK for the given CL.
 */
export function registerShelve(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; d?: boolean }) => {
    return runCommand("shelve", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      const rs = new ResultSet("shelve");
      if (cmdOpts.d) {
        await deleteShelf(ctx.workspaceDir, cl);
        rs.addRecord([{ tag: "action", value: "deleted" }, { tag: "cl", value: cl }], `Shelf for change ${cl} deleted.`);
        return rs;
      }
      // Hold the WORKSPACE lock across the conflict read (inside buildPendingArchive)
      // AND the archive write, which streams file-backed entry bytes. Dropping it
      // between would let a concurrent pull materialize markers mid-stream.
      // writeShelfArchive locks the shelves dir (a different target), so this does
      // not re-enter the WORKSPACE lock.
      const built = await withLock(ctx.workspaceDir, async () => {
        const b = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, cl, "shelve");
        if (b.records.length === 0) {
          throw new SodaError({ sdMessage: `soda: no opened files in change ${cl}.` });
        }
        await writeShelfArchive(ctx.workspaceDir, cl, b.manifestText, b.entries);
        return b;
      });
      rs.addRecord(
        [
          { tag: "action", value: "shelved" },
          { tag: "cl", value: cl },
          { tag: "fileCount", value: built.records.length },
        ],
        `Change ${cl} files shelved (${built.records.length}).`,
      );
      return rs;
    });
  };
}
