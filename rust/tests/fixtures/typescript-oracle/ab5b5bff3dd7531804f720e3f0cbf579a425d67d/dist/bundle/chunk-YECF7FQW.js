import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  decodeManifest,
  facetNames,
  facetStem
} from "./chunk-WS73DXWQ.js";
import {
  readArchive,
  writeArchive
} from "./chunk-QCC7B5UR.js";
import {
  withLock
} from "./chunk-EV4QPXXP.js";
import {
  ensureDir,
  shelvesRoot
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/workspace/shelves.ts
import path from "node:path";
import crypto from "node:crypto";
function shelfPath(workspaceDir, id) {
  return path.join(shelvesRoot(workspaceDir), `${id}.dpk`);
}
async function writeShelfArchive(workspaceDir, id, manifestText, entries) {
  return withLock(shelvesRoot(workspaceDir), async () => {
    const root = shelvesRoot(workspaceDir);
    ensureDir(root);
    const manifestEntry = { name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") };
    const finalPath = shelfPath(workspaceDir, id);
    const tempPath = path.join(root, `${path.basename(finalPath)}.${process.pid}.${crypto.randomUUID()}.tmp`);
    let backupPath = null;
    try {
      await writeArchive(tempPath, [manifestEntry, ...entries]);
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
            sdMessage: `soda: shelf replacement for ${finalPath} failed and could not restore the previous archive: ${err instanceof Error ? err.message : String(err)}; restore failed: ${restoreErr instanceof Error ? restoreErr.message : String(restoreErr)}`
          });
        }
      }
      throw err instanceof Error ? err : new SodaError({ sdMessage: `soda: shelf replacement for ${finalPath} failed: ${String(err)}` });
    }
  });
}
async function deleteShelf(workspaceDir, id) {
  return withLock(shelvesRoot(workspaceDir), async () => {
    const p = shelfPath(workspaceDir, id);
    if (fs.existsSync(p)) {
      fs.rmSync(p, { force: true });
    }
  });
}
async function readShelf(workspaceDir, id) {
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
  const files = decoded.records.map((r) => ({
    depotPath: r.depotSpec,
    action: toOpenAction(r),
    type: r.type,
    content: r.action === "delete" ? null : changedFacet(r, entries),
    orig: r.action === "add" ? null : origFacet(r, entries)
  }));
  return { description: decoded.meta.description, files, provenance: decoded.meta.provenance ?? {} };
}
async function summarizeShelf(workspaceDir, id) {
  const shelf = await readShelf(workspaceDir, id);
  if (!shelf) {
    return null;
  }
  return { description: shelf.description, fileCount: shelf.files.length };
}
function changedFacet(r, entries) {
  const names = facetNames(facetStem(r.seqno, r.depotSpec, r.baseRev));
  return entries.get(names.changed) ?? null;
}
function origFacet(r, entries) {
  const names = facetNames(facetStem(r.seqno, r.depotSpec, r.baseRev));
  return entries.get(names.orig) ?? null;
}
function toOpenAction(r) {
  if (r.action === "edit" || r.action === "add" || r.action === "delete") {
    return r.action;
  }
  throw new SodaError({ sdMessage: `${r.depotSpec} - shelf record action "${r.action}" is not supported.` });
}

export {
  writeShelfArchive,
  deleteShelf,
  readShelf,
  summarizeShelf
};
