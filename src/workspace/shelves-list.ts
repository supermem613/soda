import { fs } from "../platform/hostFs.js";
import path from "node:path";

import { shelvesRoot } from "./paths.js";

export interface ShelfEntry {
  cl: string;
  path: string;
}

export function listShelfEntries(workspaceDir: string): ShelfEntry[] {
  const root = shelvesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs
    .readdirSync(root, { withFileTypes: true })
    .filter((d) => d.isFile() && d.name.endsWith(".dpk"))
    .map((d) => ({ cl: d.name.slice(0, -".dpk".length), path: path.join(root, d.name) }));
}

export function listShelves(workspaceDir: string): string[] {
  return listShelfEntries(workspaceDir).map((entry) => entry.cl);
}
