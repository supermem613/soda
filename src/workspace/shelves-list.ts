import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { shelvesRoot } from "./paths.js";
import { migrateLegacyShelves, readManifest } from "./shelfManifest.js";

export interface ShelfEntry {
  id: string;
  sourceCl: string;
  path: string;
}

export function listShelfEntries(workspaceDir: string): ShelfEntry[] {
  const root = shelvesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }

  migrateLegacyShelves(workspaceDir);
  const manifest = readManifest(workspaceDir);
  return Object.values(manifest.shelves).map((entry) => ({
    id: entry.id,
    sourceCl: entry.sourceCl,
    path: path.join(root, `${entry.id}.dpk`),
  }));
}

export function listShelves(workspaceDir: string): string[] {
  return listShelfEntries(workspaceDir).map((entry) => entry.id);
}
