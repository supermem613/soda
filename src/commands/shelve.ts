import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { deleteShelf, readShelf, summarizeShelf, writeShelfArchive } from "../workspace/shelves.js";
import { buildPendingArchive } from "../pack/pending.js";
import { withLock } from "../workspace/locks.js";
import { SodaError } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { listShelfEntries } from "../workspace/shelves-list.js";
import { drainPendingChangelist, writeJsonAtomic } from "../workspace/pending.js";
import { pendingPath } from "../workspace/paths.js";

/**
 * `sd shelf save <cl>` — back a pending CL up to a workspace DPK.
 *
 * Pack all opened files in the CL into <repo>/.sd/shelves/<cl>.dpk.
 * The working tree stays intact, and once the archive is durably written the
 * source CL is drained from pending state so the shelf is an inspectable
 * snapshot the user can later restore or delete.
 * soda never writes to git stash.
 */
export function registerShelveSave(globals: SdGlobalOpts) {
  return async (cl: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const target = cl ?? DEFAULT_CL;
      const rs = new ResultSet("shelf save");
      // Hold the WORKSPACE lock across the conflict read (inside buildPendingArchive)
      // AND the archive write, which streams file-backed entry bytes. Dropping it
      // between would let a concurrent pull materialize markers mid-stream.
      // writeShelfArchive locks the shelves dir (a different target), so this does
      // not re-enter the WORKSPACE lock.
      const built = await withLock(ctx.workspaceDir, async () => {
        const b = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, target, "shelf save");
        if (b.records.length === 0) {
          throw new SodaError({ sdMessage: `soda: no opened files in change ${target}.` });
        }
        await writeShelfArchive(ctx.workspaceDir, target, b.manifestText, b.entries);
        drainPendingChangelist(b.pending, target, b.records.map((record) => record.depotSpec));
        writeJsonAtomic(pendingPath(ctx.workspaceDir, ctx.wtName), b.pending);
        return b;
      });
      rs.addRecord(
        [
          { tag: "action", value: "shelved" },
          { tag: "cl", value: target },
          { tag: "fileCount", value: built.records.length },
        ],
        `Change ${target} files shelved (${built.records.length}).`,
      );
      return rs;
    });
  };
}

export function registerShelveList(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("shelf", globals, async (ctx) => {
      const rs = new ResultSet("shelf list");
      for (const entry of listShelfEntries(ctx.workspaceDir)) {
        const summary = await summarizeShelf(ctx.workspaceDir, entry.cl);
        rs.addRecord(
          [
            { tag: "cl", value: entry.cl },
            { tag: "fileCount", value: summary?.fileCount ?? 0 },
            { tag: "description", value: summary?.description ?? "" },
          ],
          `${entry.cl} - ${summary?.fileCount ?? 0} file(s)`,
        );
      }
      return rs;
    });
  };
}

export function registerShelveShow(globals: SdGlobalOpts) {
  return async (cl: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const shelf = await readShelf(ctx.workspaceDir, cl);
      if (!shelf) {
        throw new SodaError({ sdMessage: `soda: no shelf for change ${cl}.` });
      }
      const rs = new ResultSet("shelf show");
      for (const file of shelf.files) {
        rs.addRecord(
          [
            { tag: "cl", value: cl },
            { tag: "path", value: depotToRepoRel(file.depotPath) },
            { tag: "action", value: file.action },
            { tag: "type", value: file.type },
          ],
          `${file.depotPath} - ${file.action}`,
        );
      }
      return rs;
    });
  };
}

export function registerShelveDelete(globals: SdGlobalOpts) {
  return async (cl: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const rs = new ResultSet("shelf delete");
      const exists = await readShelf(ctx.workspaceDir, cl);
      if (!exists) {
        throw new SodaError({ sdMessage: `soda: no shelf for change ${cl}.` });
      }
      await deleteShelf(ctx.workspaceDir, cl);
      rs.addRecord([{ tag: "cl", value: cl }, { tag: "deleted", value: true }], `Shelf for change ${cl} deleted.`);
      return rs;
    });
  };
}
