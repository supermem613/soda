import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  writeJsonAtomic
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
import {
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/workspace/shelfId.ts
import { randomBytes } from "node:crypto";
var CROCKFORD_BASE32_ALPHABET = "0123456789abcdefghjkmnpqrstvwxyz";
function generateShelfId() {
  const bytes = randomBytes(7);
  const groups = [];
  let bitIndex = 0;
  for (let i = 0; i < 10; i += 1) {
    const byteIndex = Math.floor(bitIndex / 8);
    const bitOffset = bitIndex % 8;
    let value = bytes[byteIndex] >> bitOffset;
    if (bitOffset > 0 && byteIndex + 1 < bytes.length) {
      value |= bytes[byteIndex + 1] << 8 - bitOffset;
    }
    groups.push(CROCKFORD_BASE32_ALPHABET[value & 31]);
    bitIndex += 5;
  }
  return `s-${groups.join("")}`;
}
function isValidShelfId(s) {
  if (!isRuntimeString(s)) {
    return false;
  }
  return /^s-[0-9a-hjkmnp-tv-z]{10}$/.test(s);
}
function mintShelfId(exists) {
  const maxAttempts = 1e3;
  for (let attempt = 0; attempt < maxAttempts; attempt += 1) {
    const candidate = generateShelfId();
    if (!exists(candidate)) {
      return candidate;
    }
  }
  throw new Error("Could not mint a unique shelf ID after 1000 attempts");
}

// src/workspace/shelfManifest.ts
import path from "node:path";
var CURRENT_FORMAT_VERSION = 1;
function indexPath(workspaceDir) {
  return path.join(shelvesRoot(workspaceDir), "index.json");
}
function fileTimestamp(p) {
  try {
    return fs.statSync(p).mtime.toISOString();
  } catch {
    return (/* @__PURE__ */ new Date()).toISOString();
  }
}
function readManifest(workspaceDir) {
  const p = indexPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return { formatVersion: CURRENT_FORMAT_VERSION, shelves: {} };
  }
  const parsed = (
    /* SAFETY: asserted as { formatVersion?: unknown; shelves?: Record<string, ShelfManifestEntry> }. */
    JSON.parse(fs.readFileSync(p, "utf8"))
  );
  const formatVersion = parsed.formatVersion;
  if (!isRuntimeNumber(formatVersion) || formatVersion > CURRENT_FORMAT_VERSION) {
    throw new SodaError({ sdMessage: `soda: shelf manifest at ${p} has unsupported formatVersion ${String(formatVersion)}.` });
  }
  return { formatVersion, shelves: parsed.shelves ?? {} };
}
function writeManifest(workspaceDir, manifest) {
  ensureDir(shelvesRoot(workspaceDir));
  writeJsonAtomic(indexPath(workspaceDir), { formatVersion: CURRENT_FORMAT_VERSION, shelves: manifest.shelves });
}
function manifestEntry(workspaceDir, id) {
  return readManifest(workspaceDir).shelves[id] ?? null;
}
function upsertManifestEntry(workspaceDir, entry) {
  const manifest = readManifest(workspaceDir);
  manifest.shelves[entry.id] = entry;
  writeManifest(workspaceDir, manifest);
}
function removeManifestEntry(workspaceDir, id) {
  const manifest = readManifest(workspaceDir);
  if (manifest.shelves[id] !== void 0) {
    delete manifest.shelves[id];
    writeManifest(workspaceDir, manifest);
  }
}
function migrateLegacyShelves(workspaceDir) {
  const root = shelvesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return;
  }
  const manifest = readManifest(workspaceDir);
  const files = fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isFile() && entry.name.endsWith(".dpk"));
  const exists = (candidate) => manifest.shelves[candidate] !== void 0 || fs.existsSync(path.join(root, `${candidate}.dpk`));
  let changed = false;
  for (const file of files) {
    const name = file.name;
    const stem = name.slice(0, -".dpk".length);
    const p = path.join(root, name);
    if (isValidShelfId(stem)) {
      if (manifest.shelves[stem] === void 0) {
        manifest.shelves[stem] = {
          id: stem,
          sourceCl: stem,
          name: stem,
          timestamp: fileTimestamp(p)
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
        timestamp: fileTimestamp(newPath)
      };
      changed = true;
    }
  }
  if (changed) {
    writeManifest(workspaceDir, manifest);
  }
}

// src/workspace/shelves-list.ts
import path2 from "node:path";
function listShelfEntries(workspaceDir) {
  const root = shelvesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  migrateLegacyShelves(workspaceDir);
  const manifest = readManifest(workspaceDir);
  return Object.values(manifest.shelves).map((entry) => ({
    id: entry.id,
    sourceCl: entry.sourceCl,
    path: path2.join(root, `${entry.id}.dpk`)
  }));
}
function listShelves(workspaceDir) {
  return listShelfEntries(workspaceDir).map((entry) => entry.id);
}

export {
  mintShelfId,
  readManifest,
  manifestEntry,
  upsertManifestEntry,
  removeManifestEntry,
  listShelfEntries,
  listShelves
};
