import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { deleteShelf, writeShelfArchive } from "../sidecar/shelves.js";
import { buildPendingArchive } from "../pack/pending.js";
import { SodaError } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd shelve [-c <cl>] [-d] — back a pending CL up to a sidecar DPK.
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
        await deleteShelf(ctx.sidecarDir, cl);
        rs.addRecord([{ tag: "action", value: "deleted" }, { tag: "cl", value: cl }], `Shelf for change ${cl} deleted.`);
        return rs;
      }
      const built = await buildPendingArchive(ctx.sidecarDir, ctx.wtName, ctx.repoRoot, cl);
      if (built.records.length === 0) {
        throw new SodaError({ sdMessage: `soda: no opened files in change ${cl}.` });
      }
      await writeShelfArchive(ctx.sidecarDir, cl, built.manifestText, built.entries);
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
