import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { deleteShelf, readShelf, summarizeShelf, writeShelfArchive } from "../workspace/shelves.js";
import { buildPendingArchive } from "../pack/pending.js";
import { withLock } from "../workspace/locks.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { listShelfEntries } from "../workspace/shelves-list.js";
import { revertOpenedFiles } from "./revert.js";
import { mintShelfId } from "../workspace/shelfId.js";
import { manifestEntry, readManifest, removeManifestEntry, upsertManifestEntry } from "../workspace/shelfManifest.js";
import { collectUnrestoredPaths, prepareShelfRestoration } from "../workspace/shelfSaveVerify.js";
import { resolvePendingClOperand, resolveShelfOperand } from "../workspace/resolveOperand.js";
import { readPending } from "../workspace/pending.js";

/**
 * `sd shelf save [cl]` — move a pending CL into a workspace DPK.
 *
 * Pack all opened files in the CL into <repo>/.sd/shelves/<id>.dpk, then consume
 * the source CL: the shelved working files are restored to their have-rev and
 * the pending record is drained, so save is a one-way transform that leaves a
 * clean workspace and prints the minted shelf id. The archive is published and
 * verified before the working tree is touched, so an archive-write failure
 * aborts without leaving the tree half-transformed. soda never writes to git
 * stash.
 *
 * When cl is omitted, resolve to the non-empty default CL, else the sole
 * non-empty pending CL; refuse with candidates when that is ambiguous.
 */
export function registerShelveSave(globals: SdGlobalOpts) {
  return async (cl?: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const resolved = resolvePendingClOperand(cl, pending, { commandHint: "sd shelf save" });
      const target = resolved.cl;
      const rs = new ResultSet("shelf save");
      // Hold the WORKSPACE lock across the conflict read (inside buildPendingArchive)
      // AND the archive write, which streams file-backed entry bytes. Dropping it
      // between would let a concurrent pull materialize markers mid-stream.
      // writeShelfArchive locks the shelves dir (a different target), so this does
      // not re-enter the WORKSPACE lock.
      const built = await withLock(ctx.workspaceDir, async () => {
        const prepared = await prepareShelfRestoration(ctx, readPending(ctx.workspaceDir, ctx.wtName), target);
        const b = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, target, "shelf save", prepared.ownership);
        if (b.records.length === 0) {
          throw new SodaError({ sdMessage: `soda: no opened files in change ${target}.` });
        }
        void readManifest(ctx.workspaceDir);
        const id = mintShelfId((candidate) => manifestEntry(ctx.workspaceDir, candidate) !== null);
        // Publish the archive and its manifest entry FIRST. writeShelfArchive
        // reread-verifies the archive before it goes live, so if anything here
        // throws we abort before the working tree is touched below.
        await writeShelfArchive(ctx.workspaceDir, id, b.manifestText, b.entries);
        upsertManifestEntry(ctx.workspaceDir, { id, sourceCl: target, name: target, timestamp: new Date().toISOString() });
        return { b, id, prepared };
      });
      // Consume the source CL: restore the shelved working files to have-rev and
      // drain the pending record, leaving a clean workspace. Runs outside the
      // save lock because revertOpenedFiles takes the workspace lock through its
      // own carry-guarded mutation, and proper-lockfile is not re-entrant.
      await revertOpenedFiles(ctx, [], { a: true, c: target }, undefined, undefined, built.prepared);
      // Defense in depth: save promises a clean one-way transform, so every
      // whole-file path it touched must sit at its have-rev now. If a restore
      // write was reported as applied while the worktree kept the shelved bytes,
      // fail loudly instead of returning a false clean result. The archive
      // already holds the work, so this is recoverable via shelf restore.
      const unrestored = collectUnrestoredPaths(built.b.pending, target, ctx.repoRoot, built.prepared.restored);
      if (unrestored.length > 0) {
        throw new SodaError({
          sdMessage: `soda: shelf ${built.id} was saved but the working tree was not fully restored: ${unrestored.join(", ")}.`,
          hint: `Your work is safe in shelf ${built.id}. Run 'sd shelf restore ${built.id}' to re-materialize it, then retry, or reset the listed path(s) to their committed version.`,
        });
      }
      rs.addRecord(
        [
          { tag: "action", value: "shelved" },
          { tag: "id", value: built.id },
          { tag: "sourceCl", value: target },
          { tag: "fileCount", value: built.b.records.length },
          { tag: "inferred", value: resolved.inferred },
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
  return async (id?: string) => {
    return runCommand("shelf", globals, async (ctx) => {
      const resolved = resolveShelfOperand(id, listShelfEntries(ctx.workspaceDir), {
        commandHint: "sd shelf show",
      });
      const shelfId = resolved.id;
      const shelf = await readShelf(ctx.workspaceDir, shelfId);
      if (!shelf) {
        throw new SodaError({ sdMessage: `soda: no shelf ${shelfId}.` });
      }
      const rs = new ResultSet("shelf show");
      const meta = manifestEntry(ctx.workspaceDir, shelfId);
      for (const file of shelf.files) {
        rs.addRecord(
          [
            { tag: "id", value: shelfId },
            { tag: "sourceCl", value: meta?.sourceCl ?? "" },
            { tag: "path", value: depotToRepoRel(file.depotPath) },
            { tag: "action", value: file.action },
            { tag: "type", value: file.type },
            { tag: "inferred", value: resolved.inferred },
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
