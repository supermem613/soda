import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  resolveRepoWorktreePath
} from "./chunk-ANZCHQB5.js";
import {
  ConfigResolver
} from "./chunk-IPXSZ7BA.js";
import {
  mutateGlobalSidequests,
  pal,
  profileSidequestsRoot,
  readGlobalSidequests
} from "./chunk-EV4QPXXP.js";
import {
  mainGitDir
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isObjectOrNull,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/sidequest/metadata.ts
var SIDEQUEST_METADATA_MAX_KEY_BYTES = 1024;
var SIDEQUEST_METADATA_MAX_VALUE_BYTES = 1024;
var SIDEQUEST_METADATA_MAX_PAIRS = 32;
var SIDEQUEST_METADATA_MAX_TOTAL_BYTES = 16 * 1024;
function utf8Bytes(text) {
  return Buffer.byteLength(text, "utf8");
}
function validateSidequestMetadata(input) {
  if (input === void 0 || input === null) {
    return { ok: true, metadata: void 0 };
  }
  if (!isObjectOrNull(input) || Array.isArray(input)) {
    return { ok: false, reason: "sidequest metadata must be an object of string pairs" };
  }
  const entries = Object.entries(input);
  if (entries.length === 0) {
    return { ok: true, metadata: void 0 };
  }
  if (entries.length > SIDEQUEST_METADATA_MAX_PAIRS) {
    return {
      ok: false,
      reason: `sidequest metadata pair count ${entries.length} exceeds limit ${SIDEQUEST_METADATA_MAX_PAIRS}`
    };
  }
  const metadata = {};
  let total = 0;
  for (const [key, value] of entries) {
    if (!isRuntimeString(key) || key.length === 0) {
      return { ok: false, reason: "sidequest metadata keys must be non-empty strings" };
    }
    if (!isRuntimeString(value)) {
      return { ok: false, reason: `sidequest metadata value for key ${key} must be a string` };
    }
    const keyBytes = utf8Bytes(key);
    if (keyBytes > SIDEQUEST_METADATA_MAX_KEY_BYTES) {
      return {
        ok: false,
        reason: `sidequest metadata key exceeds per-key byte cap ${SIDEQUEST_METADATA_MAX_KEY_BYTES}`
      };
    }
    const valueBytes = utf8Bytes(value);
    if (valueBytes > SIDEQUEST_METADATA_MAX_VALUE_BYTES) {
      return {
        ok: false,
        reason: `sidequest metadata value exceeds per-value byte cap ${SIDEQUEST_METADATA_MAX_VALUE_BYTES}`
      };
    }
    total += keyBytes + valueBytes;
    if (total > SIDEQUEST_METADATA_MAX_TOTAL_BYTES) {
      return {
        ok: false,
        reason: `sidequest metadata total UTF-8 bytes exceed budget ${SIDEQUEST_METADATA_MAX_TOTAL_BYTES}`
      };
    }
    metadata[key] = value;
  }
  return { ok: true, metadata };
}
function parseMetadataAssignment(raw) {
  const eq = raw.indexOf("=");
  if (eq <= 0) {
    throw new Error(`invalid metadata pair '${raw}'; expected key=value`);
  }
  return { key: raw.slice(0, eq), value: raw.slice(eq + 1) };
}
function metadataFromAssignments(rawPairs) {
  if (rawPairs.length === 0) {
    return { ok: true, metadata: void 0 };
  }
  const bag = {};
  for (const raw of rawPairs) {
    const { key, value } = parseMetadataAssignment(raw);
    bag[key] = value;
  }
  return validateSidequestMetadata(bag);
}
function readSidequestMetadata(entry) {
  if (!entry || entry.metadata === void 0 || entry.metadata === null) {
    return {};
  }
  if (!isObjectOrNull(entry.metadata) || Array.isArray(entry.metadata)) {
    return {};
  }
  const out = {};
  for (const [key, value] of Object.entries(entry.metadata)) {
    if (isRuntimeString(key) && isRuntimeString(value)) {
      out[key] = value;
    }
  }
  return out;
}
function metadataFieldForWrite(metadata) {
  if (!metadata || Object.keys(metadata).length === 0) {
    return void 0;
  }
  return metadata;
}
function applyMetadataMutation(current, mutation) {
  const base = { ...current ?? {} };
  if (mutation.ifMatch) {
    for (const [key, expected] of Object.entries(mutation.ifMatch)) {
      const actual = base[key];
      if (actual !== expected) {
        return {
          ok: false,
          casFailed: true,
          reason: `sidequest metadata CAS failed for key ${key}: expected ${JSON.stringify(expected)}, found ${actual === void 0 ? "<absent>" : JSON.stringify(actual)}`
        };
      }
    }
  }
  let next = mutation.clear ? {} : { ...base };
  if (mutation.unset) {
    for (const key of mutation.unset) {
      delete next[key];
    }
  }
  if (mutation.set) {
    Object.assign(next, mutation.set);
  }
  const validated = validateSidequestMetadata(next);
  if (!validated.ok) {
    return validated;
  }
  return { ok: true, metadata: validated.metadata };
}
function metadataForEmit(metadata) {
  const bag = metadata ?? {};
  const keys = Object.keys(bag).sort((a, b) => a.localeCompare(b));
  if (keys.length === 0) {
    return null;
  }
  const out = {};
  for (const key of keys) {
    out[key] = bag[key];
  }
  return out;
}

// src/workspace/sidequestReclaim.ts
import path from "node:path";
function resolveSidequestRoot(repoRoot, workspaceDir, rootOpt, homeDir, workingDir = process.cwd()) {
  if (rootOpt) {
    return resolveRepoWorktreePath(workingDir, rootOpt);
  }
  const configured = new ConfigResolver({ repoRoot, workspaceDir }).resolve("sidequest.root");
  return configured ? path.resolve(configured.value) : profileSidequestsRoot(homeDir);
}
function worktreeDirOwner(dir) {
  try {
    const dotGit = path.join(dir, ".git");
    const stat = fs.statSync(dotGit);
    if (stat.isDirectory()) {
      return path.resolve(dir);
    }
    const content = fs.readFileSync(dotGit, "utf8").trim();
    const line = content.split(/\r?\n/).find((l) => l.startsWith("gitdir: "));
    if (!line) {
      return null;
    }
    const gd = line.substring("gitdir: ".length).trim();
    const wtGitDir = path.isAbsolute(gd) ? gd : path.resolve(dir, gd);
    const commondir = path.join(wtGitDir, "commondir");
    let commonGitDir;
    if (fs.existsSync(commondir)) {
      const rel = fs.readFileSync(commondir, "utf8").trim();
      commonGitDir = path.isAbsolute(rel) ? rel : path.resolve(wtGitDir, rel);
    } else {
      commonGitDir = path.resolve(wtGitDir, "..", "..");
    }
    return path.resolve(path.dirname(commonGitDir));
  } catch {
    return null;
  }
}
function clearReadOnlyRecursive(target) {
  let stat;
  try {
    stat = fs.lstatSync(target);
  } catch {
    return;
  }
  try {
    fs.chmodSync(target, 448);
  } catch {
  }
  if (stat.isDirectory()) {
    let children = [];
    try {
      children = fs.readdirSync(target);
    } catch {
      return;
    }
    for (const child of children) {
      clearReadOnlyRecursive(path.join(target, child));
    }
  }
}
function removePathFallback(target) {
  if (!fs.existsSync(target)) {
    return true;
  }
  try {
    fs.rmSync(target, { recursive: true, force: true });
  } catch {
    clearReadOnlyRecursive(target);
    try {
      fs.rmSync(target, { recursive: true, force: true });
    } catch {
      return false;
    }
  }
  return !fs.existsSync(target);
}
function tryRemoveWorktreeDir(repoRoot, dir) {
  pal.worktree.removeForce(dir, repoRoot);
  pal.worktree.prune(repoRoot);
  if (!fs.existsSync(dir)) {
    return true;
  }
  try {
    fs.rmSync(dir, { recursive: true, force: true });
  } catch {
    clearReadOnlyRecursive(dir);
    try {
      fs.rmSync(dir, { recursive: true, force: true });
    } catch {
    }
  }
  return !fs.existsSync(dir);
}
function hollowWorktreeDir(dir) {
  let children;
  try {
    children = fs.readdirSync(dir);
  } catch {
    return;
  }
  for (const child of children) {
    if (child === ".git") {
      continue;
    }
    const target = path.join(dir, child);
    try {
      fs.rmSync(target, { recursive: true, force: true });
    } catch {
      clearReadOnlyRecursive(target);
      try {
        fs.rmSync(target, { recursive: true, force: true });
      } catch {
      }
    }
  }
}
function cwdContainsPath(cwd, target) {
  const resolvedCwd = path.resolve(cwd);
  const resolvedTarget = path.resolve(target);
  const relative = path.relative(resolvedTarget, resolvedCwd);
  return relative === "" || !relative.startsWith("..") && !path.isAbsolute(relative);
}
async function reclaimRegisteredOrphanedSidequests(targets, homeDir, remover = tryRemoveWorktreeDir, opts = {}) {
  const results = [];
  const registry = readGlobalSidequests(homeDir);
  for (const target of targets) {
    const entry = registry.sidequests[target.name];
    if (entry && entry.state !== "orphaned") {
      results.push({ name: target.name, path: target.path, status: "skipped" });
      continue;
    }
    if (opts.currentCwd && cwdContainsPath(opts.currentCwd, target.path)) {
      results.push({ name: target.name, path: target.path, status: "retained" });
      continue;
    }
    try {
      const originRepoMissing = !fs.existsSync(target.repoRoot);
      const removed = originRepoMissing ? removePathFallback(target.path) : remover(target.repoRoot, target.path);
      if (removed) {
        await mutateGlobalSidequests(homeDir, (s) => {
          delete s.sidequests[target.name];
        });
        results.push({ name: target.name, path: target.path, status: "removed" });
      } else {
        results.push({ name: target.name, path: target.path, status: "retained" });
      }
    } catch {
      results.push({ name: target.name, path: target.path, status: "retained" });
    }
  }
  return results;
}
async function sweepOrphanedSidequests(repoRoot, homeDir, remover = tryRemoveWorktreeDir) {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  let targets;
  try {
    targets = Object.values(readGlobalSidequests(homeDir).sidequests).filter((e) => e.state === "orphaned" && path.resolve(e.repoRoot) === path.resolve(mainRepoRoot)).map((e) => ({ name: e.name, path: e.path, repoRoot: e.repoRoot }));
  } catch {
    return;
  }
  try {
    await reclaimRegisteredOrphanedSidequests(targets, homeDir, remover, { currentCwd: process.cwd() });
  } catch {
  }
}
async function auditSidequestRoot(repoRoot, root, opts) {
  const mainRepoRoot = path.resolve(path.dirname(mainGitDir(repoRoot)));
  let entries = [];
  try {
    entries = Object.values(readGlobalSidequests(opts.homeDir).sidequests);
  } catch {
    entries = [];
  }
  const entryByPath = /* @__PURE__ */ new Map();
  for (const e of entries) {
    entryByPath.set(path.resolve(e.path), e);
  }
  const ownsEntry = (e) => path.resolve(e.repoRoot) === mainRepoRoot;
  const candidates = /* @__PURE__ */ new Map();
  for (const e of entries) {
    if (ownsEntry(e) && e.state === "orphaned") {
      candidates.set(path.resolve(e.path), e.path);
    }
  }
  let dirents = [];
  try {
    dirents = fs.readdirSync(root, { withFileTypes: true });
  } catch {
  }
  for (const d of dirents) {
    if (!d.isDirectory()) {
      continue;
    }
    const full = path.join(root, d.name);
    const resolved = path.resolve(full);
    const backing = entryByPath.get(resolved);
    if (backing) {
      if (ownsEntry(backing) && backing.state === "orphaned") {
        candidates.set(resolved, full);
      }
      continue;
    }
    const owner = worktreeDirOwner(full);
    if (owner === null || owner === mainRepoRoot) {
      candidates.set(resolved, full);
    }
  }
  const reclaimable = [...candidates.values()];
  if (!opts.fix) {
    return { reclaimable, removed: [], retained: [] };
  }
  const removed = [];
  const retained = [];
  for (const [resolved, display] of candidates) {
    const match = entryByPath.get(resolved);
    if (tryRemoveWorktreeDir(repoRoot, display)) {
      removed.push(display);
      if (match) {
        await mutateGlobalSidequests(opts.homeDir, (s) => {
          delete s.sidequests[match.name];
        });
      }
    } else {
      retained.push(display);
    }
  }
  return { reclaimable, removed, retained };
}

export {
  SIDEQUEST_METADATA_MAX_KEY_BYTES,
  SIDEQUEST_METADATA_MAX_VALUE_BYTES,
  SIDEQUEST_METADATA_MAX_PAIRS,
  SIDEQUEST_METADATA_MAX_TOTAL_BYTES,
  validateSidequestMetadata,
  parseMetadataAssignment,
  metadataFromAssignments,
  readSidequestMetadata,
  metadataFieldForWrite,
  applyMetadataMutation,
  metadataForEmit,
  resolveSidequestRoot,
  tryRemoveWorktreeDir,
  hollowWorktreeDir,
  reclaimRegisteredOrphanedSidequests,
  sweepOrphanedSidequests,
  auditSidequestRoot
};
