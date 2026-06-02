import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, shelvesRoot } from "./paths.js";
import type { OpenedFile, ShelfMeta } from "../domain/types.js";

/**
 * Shelves are plain file copies under ~/.sd/repos/<id>/shelves/<cl>/.
 * I2 forbids git-stash-backed shelving because either it collides with the
 * user's stash stack (refs/stash) or git GC silently drops orphaned commits.
 * Plain file copies side-step both problems and survive any repo wipe.
 */

function shelfDir(repoId: string, cl: string): string {
  return path.join(shelvesRoot(repoId), cl);
}

function shelfMetaPath(repoId: string, cl: string): string {
  return path.join(shelfDir(repoId, cl), "meta.json");
}

function shelfFilesRoot(repoId: string, cl: string): string {
  return path.join(shelfDir(repoId, cl), "files");
}

export interface ShelveInput {
  cl: string;
  description: string;
  files: OpenedFile[];
  resolveWorkspacePath: (depotPathOrRel: string) => string;
}

export async function writeShelf(repoId: string, input: ShelveInput): Promise<void> {
  return withLock(shelvesRoot(repoId), async () => {
    const filesRoot = shelfFilesRoot(repoId, input.cl);
    ensureDir(filesRoot);

    const meta: ShelfMeta = {
      version: 1,
      cl: input.cl,
      description: input.description,
      shelvedAt: new Date().toISOString(),
      files: input.files.map((f) => ({
        workspacePath: f.workspacePath,
        depotPath: f.depotPath,
        action: f.action,
        type: f.type,
      })),
    };

    for (const f of input.files) {
      if (f.action === "delete") {
        continue;
      }
      const src = f.workspacePath;
      const rel = depotToShelveRel(f.depotPath);
      const dst = path.join(filesRoot, rel);
      ensureDir(path.dirname(dst));
      if (fs.existsSync(src)) {
        fs.copyFileSync(src, dst);
      }
    }
    fs.writeFileSync(shelfMetaPath(repoId, input.cl), JSON.stringify(meta, null, 2) + "\n", "utf8");
  });
}

export function readShelfMeta(repoId: string, cl: string): ShelfMeta | null {
  const p = shelfMetaPath(repoId, cl);
  if (!fs.existsSync(p)) {
    return null;
  }
  try {
    return JSON.parse(fs.readFileSync(p, "utf8")) as ShelfMeta;
  } catch {
    return null;
  }
}

export function shelfExists(repoId: string, cl: string): boolean {
  return fs.existsSync(shelfMetaPath(repoId, cl));
}

export function listShelves(repoId: string): string[] {
  const root = shelvesRoot(repoId);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs
    .readdirSync(root, { withFileTypes: true })
    .filter((d) => d.isDirectory() && fs.existsSync(path.join(root, d.name, "meta.json")))
    .map((d) => d.name);
}

export async function deleteShelf(repoId: string, cl: string): Promise<void> {
  return withLock(shelvesRoot(repoId), async () => {
    const dir = shelfDir(repoId, cl);
    if (fs.existsSync(dir)) {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
}

export function shelfFileContent(repoId: string, cl: string, depotPath: string): Buffer | null {
  const p = path.join(shelfFilesRoot(repoId, cl), depotToShelveRel(depotPath));
  if (!fs.existsSync(p)) {
    return null;
  }
  return fs.readFileSync(p);
}

function depotToShelveRel(depotPath: string): string {
  const prefix = "//depot/";
  if (!depotPath.startsWith(prefix)) {
    throw new Error(`Not a depot path: ${depotPath}`);
  }
  return depotPath.substring(prefix.length);
}
