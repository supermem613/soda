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
import { mintShelfId } from "../workspace/shelfId.js";
import { manifestEntry, readManifest, removeManifestEntry, upsertManifestEntry } from "../workspace/shelfManifest.js";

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
        void readManifest(ctx.workspaceDir);
        const id = mintShelfId((candidate) => manifestEntry(ctx.workspaceDir, candidate) !== null);
        await writeShelfArchive(ctx.workspaceDir, id, b.manifestText, b.entries);
        upsertManifestEntry(ctx.workspaceDir, { id, sourceCl: target, name: target, timestamp: new Date().toISOString() });
        drainPendingChangelist(b.pending, target, b.records.map((record) => record.depotSpec));
        writeJsonAtomic(pendingPath(ctx.workspaceDir, ctx.wtName), b.pending);
        return { b, id };
      });
      rs.addRecord(
        [
          { tag: "action", value: "shelved" },
          { tag: "id", value: built.id },
          { tag: "sourceCl", value: target },
          { tag: "fileCount", value: built.b.records.length },
        ],
        `Change ${target} shelved as ${built.id} (${built.b.records.length} file(s)).`,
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
        const summary = await summarizeShelf(ctx.workspaceDir, entry.id);
        rs.addRecord(
          [
            { tag: "id", value: entry.id },
            { tag: "sourceCl", value: entry.sourceCl },
            { tag: "fileCount", value: summary?.fileCount ?? 0 },
            { tag: "description", value: summary?.description ?? "" },
          ],
          `${entry.id} - ${summary?.fileCount ?? 0} file(s)`,
        );
      }
      return rs;
    });
  };
}

export function registerShelveShow(globals: SdGlobalOpts) {
  return async (id: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const shelf = await readShelf(ctx.workspaceDir, id);
      if (!shelf) {
        throw new SodaError({ sdMessage: `soda: no shelf ${id}.` });
      }
      const rs = new ResultSet("shelf show");
      const meta = manifestEntry(ctx.workspaceDir, id);
      for (const file of shelf.files) {
        rs.addRecord(
          [
            { tag: "id", value: id },
            { tag: "sourceCl", value: meta?.sourceCl ?? "" },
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
  return async (id: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const rs = new ResultSet("shelf delete");
      const exists = await readShelf(ctx.workspaceDir, id);
      if (!exists) {
        throw new SodaError({ sdMessage: `soda: no shelf ${id}.` });
      }
      const meta = manifestEntry(ctx.workspaceDir, id);
      await deleteShelf(ctx.workspaceDir, id);
      removeManifestEntry(ctx.workspaceDir, id);
      rs.addRecord([{ tag: "id", value: id }, { tag: "sourceCl", value: meta?.sourceCl ?? "" }, { tag: "deleted", value: true }], `Shelf ${id} deleted.`);
      return rs;
    });
  };
}
