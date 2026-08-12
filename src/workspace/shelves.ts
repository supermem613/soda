import { fs } from "../platform/hostFs.js";
import path from "node:path";
import crypto from "node:crypto";
import { withLock } from "./locks.js";
import { ensureDir, shelvesRoot } from "./paths.js";
import { SodaError } from "../errors.js";
import { readArchive, writeArchive, type DpkEntry } from "../pack/zip.js";
import { decodeManifest, facetNames, facetStem, type PackRecord } from "../pack/manifest.js";
import type { OpenAction } from "../domain/types.js";
export { listShelves } from "./shelves-list.js";

/**
 * Shelves are DPK archives under <repo>/.sd/shelves/<id>.dpk. soda uses
 * the same archive format for pack/apply and shelf save/restore so there is one
 * encoder and one round-trip contract. shelf save is a local, workspace-backed
 * backup that never touches git stash: refs/stash collides with the user's own
 * stash stack, and git GC can silently drop orphaned stash commits. A workspace
 * DPK side-steps both and survives any repo wipe.
 */

export function shelfPath(workspaceDir: string, id: string): string {
  return path.join(shelvesRoot(workspaceDir), `${id}.dpk`);
}

export async function writeShelfArchive(
  workspaceDir: string,
  id: string,
  manifestText: string,
  entries: DpkEntry[],
): Promise<void> {
  return withLock(shelvesRoot(workspaceDir), async () => {
    const root = shelvesRoot(workspaceDir);
    ensureDir(root);
    const manifestEntry: DpkEntry = { name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") };
    const finalPath = shelfPath(workspaceDir, id);
    const tempPath = path.join(root, `${path.basename(finalPath)}.${process.pid}.${crypto.randomUUID()}.tmp`);
    let backupPath: string | null = null;

    try {
      await writeArchive(tempPath, [manifestEntry, ...entries]);

      // Reread-verify the freshly written archive before it replaces the live
      // copy and before any caller consumes the working tree. A corrupt or
      // truncated write is caught here while the previous archive and the
      // shelved working files are both still intact.
      const verify = await readArchive(tempPath);
      if (!verify.has("_MANIFEST")) {
        throw new SodaError({ sdMessage: `soda: shelf archive ${finalPath} failed reread verification (missing _MANIFEST).` });
      }

      if (fs.existsSync(finalPath)) {
        backupPath = path.join(root, `${path.basename(finalPath)}.${process.pid}.${crypto.randomUUID()}.bak`);
        fs.renameSync(finalPath, backupPath);
      }

      fs.renameSync(tempPath, finalPath);
      if (backupPath) {
        fs.rmSync(backupPath, { force: true });
      }
    } catch (err) {
      if (fs.existsSync(tempPath)) {
        fs.rmSync(tempPath, { force: true });
      }
      if (backupPath && fs.existsSync(backupPath)) {
        try {
          fs.renameSync(backupPath, finalPath);
        } catch (restoreErr) {
          throw new SodaError({
            sdMessage: `soda: shelf replacement for ${finalPath} failed and could not restore the previous archive: ${err instanceof Error ? err.message : String(err)}; restore failed: ${restoreErr instanceof Error ? restoreErr.message : String(restoreErr)}`,
          });
        }
      }
      throw err instanceof Error ? err : new SodaError({ sdMessage: `soda: shelf replacement for ${finalPath} failed: ${String(err)}` });
    }
  });
}

export async function deleteShelf(workspaceDir: string, id: string): Promise<void> {
  return withLock(shelvesRoot(workspaceDir), async () => {
    const p = shelfPath(workspaceDir, id);
    if (fs.existsSync(p)) {
      fs.rmSync(p, { force: true });
    }
  });
}

export interface ShelfFile {
  depotPath: string;
  action: OpenAction;
  type: string;
  /** Working-tree bytes captured at shelve time. Null for a delete record. */
  content: Buffer | null;
  /** Original bytes captured at shelve time. Null for an add or missing facet. */
  orig: Buffer | null;
}

export interface ShelfView {
  description: string;
  files: ShelfFile[];
  provenance: Record<string, string>;
}

export interface ShelfSummary {
  description: string;
  fileCount: number;
}

/**
 * Decode a shelf DPK into the per-file view needed for later restoration:
 * action, type, and the shelved content bytes (the `changed` facet). Returns
 * null when no shelf exists for the CL. The content buffer is the same WIP
 * snapshot the old plain-copy store kept, so the restore path's three-way
 * overwrite guard is unchanged.
 */
export async function readShelf(workspaceDir: string, id: string): Promise<ShelfView | null> {
  const p = shelfPath(workspaceDir, id);
  if (!fs.existsSync(p)) {
    return null;
  }
  const entries = await readArchive(p);
  const manBuf = entries.get("_MANIFEST");
  if (!manBuf) {
    throw new SodaError({ sdMessage: `soda: shelf ${p} is missing its _MANIFEST entry.` });
  }
  const decoded = decodeManifest(manBuf.toString("utf8"));
  const files: ShelfFile[] = decoded.records.map((r) => ({
    depotPath: r.depotSpec,
    action: toOpenAction(r),
    type: r.type,
    content: r.action === "delete" ? null : changedFacet(r, entries),
    orig: r.action === "add" ? null : origFacet(r, entries),
  }));
  return { description: decoded.meta.description, files, provenance: decoded.meta.provenance ?? {} };
}

export async function summarizeShelf(workspaceDir: string, id: string): Promise<ShelfSummary | null> {
  const shelf = await readShelf(workspaceDir, id);
  if (!shelf) {
    return null;
  }
  return { description: shelf.description, fileCount: shelf.files.length };
}

function changedFacet(r: PackRecord, entries: Map<string, Buffer>): Buffer | null {
  const names = facetNames(facetStem(r.seqno, r.depotSpec, r.baseRev));
  return entries.get(names.changed) ?? null;
}

function origFacet(r: PackRecord, entries: Map<string, Buffer>): Buffer | null {
  const names = facetNames(facetStem(r.seqno, r.depotSpec, r.baseRev));
  return entries.get(names.orig) ?? null;
}

function toOpenAction(r: PackRecord): OpenAction {
  if (r.action === "edit" || r.action === "add" || r.action === "delete") {
    return r.action;
  }
  // soda only ever shelves edit/add/delete CLs, so a branch/integrate record
  // means the shelf was hand-crafted or corrupt.
  throw new SodaError({ sdMessage: `${r.depotSpec} - shelf record action "${r.action}" is not supported.` });
}
