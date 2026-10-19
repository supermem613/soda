import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  deleteShelf,
  readShelf,
  summarizeShelf,
  writeShelfArchive
} from "./chunk-YECF7FQW.js";
import {
  listShelfEntries,
  manifestEntry,
  mintShelfId,
  readManifest,
  removeManifestEntry,
  upsertManifestEntry
} from "./chunk-SKXBSMAV.js";
import {
  buildPendingArchive
} from "./chunk-K2TWUPIX.js";
import {
  resolvePendingClOperand,
  resolveShelfOperand
} from "./chunk-UI4THKP5.js";
import "./chunk-WS73DXWQ.js";
import "./chunk-QCC7B5UR.js";
import {
  revertOpenedFiles
} from "./chunk-KEWHBILB.js";
import "./chunk-GYBH2HJU.js";
import "./chunk-PGKDNGCN.js";
import "./chunk-S4HSREWN.js";
import "./chunk-RU7DOJJ5.js";
import "./chunk-ANZCHQB5.js";
import "./chunk-M3UCV6DB.js";
import "./chunk-B5K2X74M.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  readPending,
  resolveHaveBlob,
  withLock,
  worktreeForm
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/workspace/shelfSaveVerify.ts
import path from "node:path";
function collectUnrestoredPaths(pending, cl, repoRoot) {
  const files = pending.changelists[cl]?.files ?? [];
  const ownership = pending.chunkOwnership ?? {};
  const unrestored = [];
  for (const f of files) {
    const rel = path.relative(repoRoot, f.workspacePath).split(path.sep).join("/");
    if ((ownership[f.depotPath]?.length ?? 0) > 0) {
      continue;
    }
    if (f.action === "add") {
      if (fs.existsSync(f.workspacePath)) {
        unrestored.push(rel);
      }
      continue;
    }
    if (!f.haveRev || f.haveRev === "0") {
      continue;
    }
    let blobSha;
    try {
      blobSha = resolveHaveBlob(f.haveRev, rel, repoRoot);
    } catch {
      unrestored.push(rel);
      continue;
    }
    let expected;
    try {
      expected = worktreeForm(repoRoot, rel, { blobSha });
    } catch {
      unrestored.push(rel);
      continue;
    }
    let actual;
    try {
      actual = fs.readFileSync(f.workspacePath);
    } catch {
      unrestored.push(rel);
      continue;
    }
    if (!expected.equals(actual)) {
      unrestored.push(rel);
    }
  }
  return unrestored;
}

// src/commands/shelve.ts
function registerShelveSave(globals) {
  return async (cl) => {
    return runCommand("shelf", globals, async (ctx) => {
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const resolved = resolvePendingClOperand(cl, pending, { commandHint: "sd shelf save" });
      const target = resolved.cl;
      const rs = new ResultSet("shelf save");
      const built = await withLock(ctx.workspaceDir, async () => {
        const b = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, target, "shelf save");
        if (b.records.length === 0) {
          throw new SodaError({ sdMessage: `soda: no opened files in change ${target}.` });
        }
        void readManifest(ctx.workspaceDir);
        const id = mintShelfId((candidate) => manifestEntry(ctx.workspaceDir, candidate) !== null);
        await writeShelfArchive(ctx.workspaceDir, id, b.manifestText, b.entries);
        upsertManifestEntry(ctx.workspaceDir, { id, sourceCl: target, name: target, timestamp: (/* @__PURE__ */ new Date()).toISOString() });
        return { b, id };
      });
      await revertOpenedFiles(ctx, [], { a: true, c: target });
      const unrestored = collectUnrestoredPaths(built.b.pending, target, ctx.repoRoot);
      if (unrestored.length > 0) {
        throw new SodaError({
          sdMessage: `soda: shelf ${built.id} was saved but the working tree was not fully restored: ${unrestored.join(", ")}.`,
          hint: `Your work is safe in shelf ${built.id}. Run 'sd shelf restore ${built.id}' to re-materialize it, then retry, or reset the listed path(s) to their committed version.`
        });
      }
      rs.addRecord(
        [
          { tag: "action", value: "shelved" },
          { tag: "id", value: built.id },
          { tag: "sourceCl", value: target },
          { tag: "fileCount", value: built.b.records.length },
          { tag: "inferred", value: resolved.inferred }
        ],
        `Change ${target} shelved as ${built.id} (${built.b.records.length} file(s)).`
      );
      return rs;
    });
  };
}
function registerShelveList(globals) {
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
            { tag: "description", value: summary?.description ?? "" }
          ],
          `${entry.id} - ${summary?.fileCount ?? 0} file(s)`
        );
      }
      return rs;
    });
  };
}
function registerShelveShow(globals) {
  return async (id) => {
    return runCommand("shelf", globals, async (ctx) => {
      const resolved = resolveShelfOperand(id, listShelfEntries(ctx.workspaceDir), {
        commandHint: "sd shelf show"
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
            { tag: "inferred", value: resolved.inferred }
          ],
          `${file.depotPath} - ${file.action}`
        );
      }
      return rs;
    });
  };
}
function registerShelveDelete(globals) {
  return async (id) => {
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
export {
  registerShelveDelete,
  registerShelveList,
  registerShelveSave,
  registerShelveShow
};
