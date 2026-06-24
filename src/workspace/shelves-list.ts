import fs from "node:fs";

import { shelvesRoot } from "./paths.js";

export function listShelves(workspaceDir: string): string[] {
  const root = shelvesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs
    .readdirSync(root, { withFileTypes: true })
    .filter((d) => d.isFile() && d.name.endsWith(".dpk"))
    .map((d) => d.name.slice(0, -".dpk".length));
}
