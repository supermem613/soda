import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { shelvesRoot, ensureDir } from "./paths.js";
import { writeJsonAtomic } from "./pending.js";
import { SodaError } from "../errors.js";
import { isValidShelfId, mintShelfId } from "./shelfId.js";
import { isRuntimeNumber } from "../domain/runtime-type.js";

export interface ShelfManifestEntry {
  id: string;
  sourceCl: string;
  name: string;
  timestamp: string;
}

export interface ShelfManifest {
  formatVersion: number;
  shelves: Record<string, ShelfManifestEntry>;
}

const CURRENT_FORMAT_VERSION = 1;

function indexPath(workspaceDir: string): string {
  return path.join(shelvesRoot(workspaceDir), "index.json");
}

function fileTimestamp(p: string): string {
  try {
    return fs.statSync(p).mtime.toISOString();
  } catch {
    return new Date().toISOString();
  }
}

export function readManifest(workspaceDir: string): ShelfManifest {
  const p = indexPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return { formatVersion: CURRENT_FORMAT_VERSION, shelves: {} };
  }

  const parsed = /* SAFETY: asserted as { formatVersion?: unknown; shelves?: Record<string, ShelfManifestEntry> }. */ JSON.parse(fs.readFileSync(p, "utf8")) as { formatVersion?: unknown; shelves?: Record<string, ShelfManifestEntry> };
  const formatVersion = parsed.formatVersion;
  if (!isRuntimeNumber(formatVersion) || formatVersion > CURRENT_FORMAT_VERSION) {
    throw new SodaError({ sdMessage: `soda: shelf manifest at ${p} has unsupported formatVersion ${String(formatVersion)}.` });
  }
  return { formatVersion, shelves: parsed.shelves ?? {} };
}

export function writeManifest(workspaceDir: string, manifest: ShelfManifest): void {
  ensureDir(shelvesRoot(workspaceDir));
  writeJsonAtomic(indexPath(workspaceDir), { formatVersion: CURRENT_FORMAT_VERSION, shelves: manifest.shelves });
}

export function manifestEntry(workspaceDir: string, id: string): ShelfManifestEntry | null {
  return readManifest(workspaceDir).shelves[id] ?? null;
}

export function upsertManifestEntry(workspaceDir: string, entry: ShelfManifestEntry): void {
  const manifest = readManifest(workspaceDir);
  manifest.shelves[entry.id] = entry;
  writeManifest(workspaceDir, manifest);
}

export function removeManifestEntry(workspaceDir: string, id: string): void {
  const manifest = readManifest(workspaceDir);
  if (manifest.shelves[id] !== undefined) {
    delete manifest.shelves[id];
    writeManifest(workspaceDir, manifest);
  }
}

export function migrateLegacyShelves(workspaceDir: string): void {
  const root = shelvesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return;
  }

  const manifest = readManifest(workspaceDir);
  const files = fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isFile() && entry.name.endsWith(".dpk"));
  const exists = (candidate: string): boolean => manifest.shelves[candidate] !== undefined || fs.existsSync(path.join(root, `${candidate}.dpk`));
  let changed = false;

  for (const file of files) {
    const name = file.name;
    const stem = name.slice(0, -".dpk".length);
    const p = path.join(root, name);

    if (isValidShelfId(stem)) {
      if (manifest.shelves[stem] === undefined) {
        manifest.shelves[stem] = {
          id: stem,
          sourceCl: stem,
          name: stem,
          timestamp: fileTimestamp(p),
        };
        changed = true;
      }
    } else {
      const id = mintShelfId(exists);
      const newPath = path.join(root, `${id}.dpk`);
      fs.renameSync(p, newPath);
      manifest.shelves[id] = {
        id,
        sourceCl: stem,
        name: stem,
        timestamp: fileTimestamp(newPath),
      };
      changed = true;
    }
  }

  if (changed) {
    writeManifest(workspaceDir, manifest);
  }
}
