import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { mutatePending, readPending } from "../sidecar/pending.js";
import { deleteShelf, listShelves, writeShelf } from "../sidecar/shelves.js";
import { SodaError } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd shelve [-c <cl>] [-d] — shelve a pending CL (P4-style).
 *
 * Without -d: snapshot all opened files into ~/.sd/repos/<id>/shelves/<cl>/.
 * With -d: delete the shelf for the given CL.
 */
export function registerShelve(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; d?: boolean }) => {
    return runCommand("shelve", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      const rs = new ResultSet("shelve");
      if (cmdOpts.d) {
        await deleteShelf(ctx.repoId, cl);
        rs.addRecord([{ tag: "action", value: "deleted" }, { tag: "change", value: cl }], `Shelf for change ${cl} deleted.`);
        return rs;
      }
      const pending = readPending(ctx.repoId, ctx.wtName);
      const ch = pending.changelists[cl];
      if (!ch || ch.files.length === 0) {
        throw new SodaError({ sdMessage: `soda: no opened files in change ${cl}.` });
      }
      await writeShelf(ctx.repoId, {
        cl,
        description: ch.description,
        files: ch.files,
        resolveWorkspacePath: (p) => p,
      });
      rs.addRecord(
        [
          { tag: "action", value: "shelved" },
          { tag: "change", value: cl },
          { tag: "fileCount", value: ch.files.length },
        ],
        `Change ${cl} files shelved (${ch.files.length}).`,
      );
      void listShelves;
      void mutatePending;
      return rs;
    });
  };
}
