import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  CONFIG_DEFAULTS,
  CONFIG_KEYS,
  DEFAULT_CL,
  DEFAULT_STREAM,
  REPO_DEFAULT_CONFIG_KEYS,
  SUBMIT_LOCK_STALE_MS,
  caseCollidingEntries,
  configValue,
  currentStream,
  dirtyCollisionVariant,
  dropAssignments,
  emptyConfig,
  findPersistentStoreDescriptorForPath,
  hashObjectForPathNoWrite,
  isAncestorAsync,
  isConfigKey,
  isLockHeld,
  isOrphanedSidequestWorktree,
  isRepoDefaultConfigKey,
  journalDir,
  lookupBlobsAtBatch,
  mutateGlobalSidequests,
  mutatePendingIfChanged,
  mutateState,
  normalizePath,
  pal,
  parseConfigFile,
  phantomEditPaths,
  profileDir,
  profileJournalDir,
  pruneEmptyNamedChangelists,
  readGlobalSidequests,
  readJsonStrict,
  readPending,
  readState,
  readStreams,
  setConfigValue,
  statusPorcelainV1ZScopedStream,
  statusPorcelainV1ZStream,
  unsetConfigValue,
  withIndependentHeartbeatLock,
  withLock,
  workspaceConfigPath,
  writeJsonAtomic
} from "./chunk-EV4QPXXP.js";
import {
  inspectGitInterlock,
  installGitInterlock
} from "./chunk-25AFDZPO.js";
import {
  bootstrapConfigEntry
} from "./chunk-3MS64B5W.js";
import {
  carryGuardDir,
  carryJournalPath,
  ensureDir,
  ensureDisabledGitHooksEmpty,
  ensureRepoLayout,
  ensureSdExcluded,
  findRepoRoot,
  isWorkspaceInitialized,
  mainGitDir,
  metaPath,
  pendingPath,
  readHeadDirect,
  repoWorkspaceDir,
  submitAtomicDir,
  unsubmitGuardDir,
  unsubmitTransactionPath,
  worktreeName,
  worktreesRoot
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  notInitialized
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs,
  getHostFs,
  isRealHostFs
} from "./chunk-3HOS3ZNI.js";
import {
  formatErrorJson,
  resultOrStructuredFragments
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import {
  require_proper_lockfile
} from "./chunk-T22NTAT5.js";
import {
  __toESM
} from "./chunk-HXGHUAAV.js";

// src/workspace/repoMeta.ts
function readJsonSafe(p, fallback) {
  try {
    if (!fs.existsSync(p)) {
      return fallback;
    }
    return (
      /* SAFETY: asserted as T. */
      JSON.parse(fs.readFileSync(p, "utf8"))
    );
  } catch {
    return fallback;
  }
}
function writeJsonAtomic2(p, value) {
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}
function readMeta(workspaceDir) {
  return readJsonSafe(metaPath(workspaceDir), null);
}
function writeMeta(workspaceDir, meta) {
  ensureDir(workspaceDir);
  writeJsonAtomic2(metaPath(workspaceDir), meta);
}

// src/domain/depotPath.ts
import path from "node:path";
var DEPOT_PREFIX = "//depot/";
var GIT_DIR_RE = /(^|[\\/])\.git([\\/]|$)/;
function safeRepoRelative(workspacePath, repoRoot) {
  const abs = path.resolve(workspacePath);
  const repoAbs = path.resolve(repoRoot);
  const rel = path.relative(repoAbs, abs);
  if (rel === "" || rel === ".") {
    throw new SodaError({ sdMessage: `${workspacePath} - is the repo root, not a file.` });
  }
  if (rel.startsWith("..") || path.isAbsolute(rel)) {
    throw new SodaError({ sdMessage: `${workspacePath} - path is not under repo root ${repoRoot}.` });
  }
  if (GIT_DIR_RE.test(rel)) {
    throw new SodaError({ sdMessage: `${workspacePath} - path is under .git/ and is not allowed.` });
  }
  return rel.split(path.sep).join("/").normalize("NFC");
}
function workspaceToDepot(workspacePath, repoRoot) {
  return DEPOT_PREFIX + safeRepoRelative(workspacePath, repoRoot);
}
function depotToWorkspace(depotPath, repoRoot) {
  if (!depotPath.startsWith(DEPOT_PREFIX)) {
    throw new SodaError({ sdMessage: `${depotPath} - not a depot path.` });
  }
  const rel = depotPath.substring(DEPOT_PREFIX.length);
  if (GIT_DIR_RE.test(rel)) {
    throw new SodaError({ sdMessage: `${depotPath} - depot path maps under .git/ and is not allowed.` });
  }
  return path.join(repoRoot, rel.split("/").join(path.sep));
}
function depotToRepoRel(depotPath) {
  return depotPath.startsWith(DEPOT_PREFIX) ? depotPath.slice(DEPOT_PREFIX.length) : depotPath;
}

// src/domain/fileType.ts
import path2 from "node:path";
var SNIFF_BYTES = 8192;
function detectFileType(absPath) {
  try {
    return isBinary(readSniffWindow(absPath)) ? "binary" : "text";
  } catch {
    return guessTypeByExtension(absPath);
  }
}
function readSniffWindow(absPath) {
  if (!isRealHostFs()) {
    return (
      /* SAFETY: asserted as Buffer. */
      fs.readFileSync(absPath)
    );
  }
  const fd = fs.openSync(absPath, "r");
  try {
    const buf = Buffer.alloc(SNIFF_BYTES);
    const read = fs.readSync(fd, buf, 0, SNIFF_BYTES, 0);
    return buf.subarray(0, read);
  } finally {
    fs.closeSync(fd);
  }
}
function guessTypeByExtension(absPath) {
  const ext = path2.extname(absPath).toLowerCase();
  return BINARY_EXT.has(ext) ? "binary" : "text";
}
function resolveFileType(absPath) {
  try {
    if (fs.lstatSync(absPath).isSymbolicLink()) {
      return "symlink";
    }
    return detectFileType(absPath);
  } catch {
    return "text";
  }
}
var BINARY_EXT = /* @__PURE__ */ new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".bmp",
  ".ico",
  ".tif",
  ".tiff",
  ".webp",
  ".pdf",
  ".zip",
  ".tar",
  ".gz",
  ".7z",
  ".rar",
  ".exe",
  ".dll",
  ".so",
  ".dylib",
  ".lib",
  ".obj",
  ".o",
  ".class",
  ".jar",
  ".wasm",
  ".mp3",
  ".mp4",
  ".mov",
  ".avi",
  ".webm",
  ".woff",
  ".woff2",
  ".ttf",
  ".otf",
  ".eot",
  ".dpk"
]);
function isBinary(buf) {
  const limit = Math.min(buf.length, SNIFF_BYTES);
  for (let i = 0; i < limit; i++) {
    if (buf[i] === 0) {
      return true;
    }
  }
  return false;
}

// src/reconcile/autoDiscovery.ts
import path3 from "node:path";
var UNTRACKED_FAST_PATH_THRESHOLD = 1e4;
function previewAutoDiscoveredPending(pending, repoRoot, scopeRepoRel, onProgress, opts = {}) {
  const discovery = collectAutoDiscovery(repoRoot, scopeRepoRel, onProgress);
  if (!discovery) {
    return { pending: structuredClone(pending), warnings: [], addedCount: 0, large: false };
  }
  if (discovery.large) {
    onProgress?.("building changelist");
  }
  const preview = structuredClone(pending);
  const { rebasedExplicit, addedCount } = applyAutoDiscovery(preview, repoRoot, discovery.byKey, discovery.headBlobs);
  const persistExplicitRebase = opts.persistExplicitRebase !== false;
  if (rebasedExplicit && scopeRepoRel === void 0 && persistExplicitRebase) {
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    writeJsonAtomic(pendingPath(workspaceDir, wtName), preview);
  }
  return { pending: preview, warnings: discovery.warnings, addedCount, large: discovery.large };
}
async function autoDiscoverPending(workspaceDir, wtName, repoRoot) {
  const discovery = collectAutoDiscovery(repoRoot);
  if (!discovery) {
    return;
  }
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const applied = applyAutoDiscovery(state, repoRoot, discovery.byKey, discovery.headBlobs);
    return applied.changed;
  });
  emitAutoDiscoveryWarnings(discovery.warnings);
}
async function autoDiscoverUnknownPending(workspaceDir, wtName, repoRoot) {
  const pending = readPending(workspaceDir, wtName);
  const known = new Set(
    Object.values(pending.changelists).flatMap((changelist) => changelist.files).map((file) => normalizePath(file.workspacePath))
  );
  const discovery = collectAutoDiscovery(repoRoot, void 0, void 0, known);
  if (!discovery) {
    return;
  }
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const applied = applyAutoDiscovery(
      state,
      repoRoot,
      discovery.byKey,
      discovery.headBlobs,
      { preserveMissingAuto: true }
    );
    return applied.changed;
  });
  emitAutoDiscoveryWarnings(discovery.warnings);
}
function collectAutoDiscovery(repoRoot, scopeRepoRel, onProgress, skipKeys) {
  if (isOrphanedSidequestWorktree(repoRoot, worktreeName(repoRoot))) {
    return null;
  }
  const scoped = scopeRepoRel !== void 0 && scopeRepoRel !== "";
  const status = scoped ? pal.index.statusFullScoped(repoRoot, [
    /* SAFETY: asserted as string. */
    scopeRepoRel
  ]) : pal.index.statusFull(repoRoot);
  if (status.status !== 0) {
    return null;
  }
  const head = readHeadDirect(repoRoot);
  const warnings = [];
  const raw = parseStatus(status.stdout, warnings);
  const candidates = skipKeys ? raw.filter((entry) => {
    const rel = entry.pathRel.split("\\").join("/");
    return !skipKeys.has(normalizePath(path3.resolve(repoRoot, rel)));
  }) : raw;
  const lookupPaths = [];
  for (const r of candidates) {
    const rel = r.pathRel.split("\\").join("/");
    if (rel.endsWith("/")) {
      continue;
    }
    lookupPaths.push(rel);
  }
  const largeBatch = lookupPaths.length > UNTRACKED_FAST_PATH_THRESHOLD;
  if (largeBatch) {
    onProgress?.(`discovered ${candidates.length} paths`);
  }
  let headBlobs;
  if (!head.sha) {
    headBlobs = /* @__PURE__ */ new Map();
  } else if (!largeBatch) {
    headBlobs = lookupBlobsAtBatch(head.sha, lookupPaths, repoRoot);
  } else {
    const headPaths = headTreePathSet(head.sha, repoRoot);
    const inHeadPaths = lookupPaths.filter((p) => headPaths.has(p));
    headBlobs = inHeadPaths.length > 0 ? lookupBlobsAtBatch(head.sha, inHeadPaths, repoRoot) : /* @__PURE__ */ new Map();
  }
  const discovered = classify(candidates, repoRoot, headBlobs, warnings, largeBatch);
  const editRels = discovered.filter((d) => d.action === "edit").map((d) => d.rel);
  const phantoms = phantomEditPaths(repoRoot, editRels);
  const trueChanges = phantoms.size === 0 ? discovered : discovered.filter((d) => !(d.action === "edit" && phantoms.has(d.rel)));
  const indexCollisions = caseCollidingEntries(repoRoot);
  const indexCollisionKeys = new Set(
    indexCollisions.flatMap((c) => c.variants.map((v) => normalizePath(path3.resolve(repoRoot, v.path))))
  );
  const nonColliding = indexCollisionKeys.size === 0 ? trueChanges : trueChanges.filter((d) => !indexCollisionKeys.has(normalizePath(d.abs)));
  for (const c of indexCollisions) {
    const dirtyPath = dirtyCollisionVariant(repoRoot, c);
    warnings.push(
      `soda: index case collision at ${c.lowerKey} (${c.variants.map((v) => v.path).join(", ")}); not auto-opening. Resolve with: sd revert ${dirtyPath} -f`
    );
  }
  const byKey = /* @__PURE__ */ new Map();
  const collisions = /* @__PURE__ */ new Set();
  for (const d of nonColliding) {
    const key = normalizePath(d.abs);
    if (byKey.has(key)) {
      const prev = byKey.get(key);
      if (prev.rel !== d.rel || prev.action !== d.action) {
        collisions.add(key);
      }
      continue;
    }
    byKey.set(key, d);
  }
  for (const key of collisions) {
    byKey.delete(key);
    warnings.push(`soda: path case collision at ${key}; skipping auto-discovery for this path.`);
  }
  return { byKey, headBlobs, warnings, large: largeBatch };
}
function applyAutoDiscovery(state, repoRoot, byKey, headBlobs, options = {}) {
  void repoRoot;
  const explicit = /* @__PURE__ */ new Set();
  const discoveredByDepot = /* @__PURE__ */ new Map();
  for (const d of byKey.values()) {
    discoveredByDepot.set(d.depot, d);
  }
  let changed = false;
  let rebasedExplicit = false;
  let addedCount = 0;
  for (const [cl, ch] of Object.entries(state.changelists)) {
    for (const f of ch.files) {
      if (cl === DEFAULT_CL && f.auto) {
        continue;
      }
      const discovered = f.auto !== true ? discoveredByDepot.get(f.depotPath) : void 0;
      if (discovered && normalizePath(f.workspacePath) !== normalizePath(discovered.abs)) {
        f.workspacePath = discovered.abs;
        changed = true;
        rebasedExplicit = true;
      }
      explicit.add(normalizePath(f.workspacePath));
    }
  }
  const defaultCh = state.changelists[DEFAULT_CL];
  if (defaultCh) {
    const before = defaultCh.files.length;
    defaultCh.files = defaultCh.files.filter((f) => {
      if (!f.auto) {
        return true;
      }
      const key = normalizePath(f.workspacePath);
      const want = byKey.get(key);
      if (!want) {
        return options.preserveMissingAuto === true;
      }
      if (want.action !== f.action) {
        return false;
      }
      return true;
    });
    if (defaultCh.files.length !== before) {
      changed = true;
    }
  }
  const haveAuto = new Set(
    (state.changelists[DEFAULT_CL]?.files ?? []).filter((f) => f.auto).map((f) => normalizePath(f.workspacePath))
  );
  const now = (/* @__PURE__ */ new Date()).toISOString();
  for (const [key, d] of byKey) {
    if (explicit.has(key)) {
      continue;
    }
    if (haveAuto.has(key)) {
      continue;
    }
    ensureDefault(state);
    const haveRev = headBlobs.get(d.rel) ?? "0";
    const entry = {
      workspacePath: d.abs,
      depotPath: d.depot,
      action: d.action,
      type: d.type,
      haveRev,
      openedAt: now,
      auto: true
    };
    state.changelists[DEFAULT_CL].files.push(entry);
    state.changelists[DEFAULT_CL].updatedAt = now;
    addedCount += 1;
    changed = true;
  }
  return { changed, rebasedExplicit, addedCount };
}
function emitAutoDiscoveryWarnings(warnings) {
  for (const w of warnings) {
    process.stderr.write(`${w}
`);
  }
}
function ensureDefault(state) {
  if (!state.changelists[DEFAULT_CL]) {
    const now = (/* @__PURE__ */ new Date()).toISOString();
    state.changelists[DEFAULT_CL] = {
      description: "",
      files: [],
      createdAt: now,
      updatedAt: now
    };
  }
}
function parseStatus(raw, warnings) {
  const out = [];
  let i = 0;
  while (i < raw.length) {
    if (i + 3 > raw.length) {
      break;
    }
    const xy = raw.substring(i, i + 2);
    i += 3;
    const nul = raw.indexOf("\0", i);
    if (nul < 0) {
      break;
    }
    const pathRel = raw.substring(i, nul);
    i = nul + 1;
    const x = xy[0];
    const y = xy[1];
    if (x === "!" && y === "!") {
      continue;
    }
    if (x === "U" || y === "U" || x === "A" && y === "A" || x === "D" && y === "D") {
      warnings.push(`soda: skipping unmerged path ${pathRel}; resolve the conflict first.`);
      continue;
    }
    if (x === "T" || y === "T") {
      warnings.push(`soda: skipping type-change at ${pathRel}; not yet supported.`);
      continue;
    }
    out.push({ xy, pathRel });
  }
  return out;
}
function headTreePathSet(headSha, repoRoot) {
  const set = /* @__PURE__ */ new Set();
  const r = pal.commit.lsTreeNameOnlyZ(headSha, repoRoot);
  if (r.status !== 0) {
    return set;
  }
  for (const p of r.stdout.split("\0")) {
    if (p) {
      set.add(p);
    }
  }
  return set;
}
function classify(raw, repoRoot, headBlobs, warnings, largeBatch) {
  const out = [];
  for (const r of raw) {
    const rel = r.pathRel.split("\\").join("/");
    if (rel.endsWith("/")) {
      continue;
    }
    const abs = path3.resolve(repoRoot, rel);
    let depot;
    try {
      depot = workspaceToDepot(abs, repoRoot);
    } catch {
      continue;
    }
    const untracked = r.xy === "??";
    const inHead = (headBlobs.get(rel) ?? null) !== null;
    const inWorktree = largeBatch && untracked ? true : isRegularFile(abs);
    let action;
    if (!inHead && inWorktree) {
      action = "add";
    } else if (inHead && !inWorktree) {
      action = "delete";
    } else if (inHead && inWorktree) {
      action = "edit";
    } else {
      warnings.push(`soda: ${rel} reported by git status but neither in HEAD nor workspace; skipping.`);
      continue;
    }
    let type;
    if (action === "delete") {
      type = "text";
    } else if (largeBatch && action === "add") {
      type = guessTypeByExtension(abs);
    } else {
      type = resolveFileType(abs);
    }
    out.push({ rel, abs, depot, action, type });
  }
  return out;
}
async function streamDefaultDiscovery(repoRoot, scopeRepoRel, skipKeys, skipDepots, onEntry, onProgress) {
  const warnings = [];
  if (isOrphanedSidequestWorktree(repoRoot, worktreeName(repoRoot))) {
    return { warnings, large: false, rebase: /* @__PURE__ */ new Map() };
  }
  const head = readHeadDirect(repoRoot);
  const headSet = head.sha ? headTreePathSet(head.sha, repoRoot) : /* @__PURE__ */ new Set();
  const collisions = caseCollidingEntries(repoRoot);
  const collisionKeys = new Set(
    collisions.flatMap((c) => c.variants.map((v) => normalizePath(path3.resolve(repoRoot, v.path))))
  );
  let count = 0;
  const editBuffer = [];
  const rebase = /* @__PURE__ */ new Map();
  const handle = (record) => {
    if (record.length < 3) {
      return;
    }
    const xy = record.slice(0, 2);
    const pathRel = record.slice(3);
    const x = xy[0];
    const y = xy[1];
    if (x === "!" && y === "!") {
      return;
    }
    if (x === "U" || y === "U" || x === "A" && y === "A" || x === "D" && y === "D") {
      warnings.push(`soda: skipping unmerged path ${pathRel}; resolve the conflict first.`);
      return;
    }
    if (x === "T" || y === "T") {
      warnings.push(`soda: skipping type-change at ${pathRel}; not yet supported.`);
      return;
    }
    const rel = pathRel.split("\\").join("/");
    if (rel.endsWith("/")) {
      return;
    }
    count += 1;
    if (count === UNTRACKED_FAST_PATH_THRESHOLD + 1) {
      onProgress?.("building changelist");
    }
    const abs = path3.resolve(repoRoot, rel);
    let depot;
    try {
      depot = workspaceToDepot(abs, repoRoot);
    } catch {
      return;
    }
    const key = normalizePath(abs);
    if (skipKeys.has(key) || collisionKeys.has(key)) {
      return;
    }
    if (skipDepots.has(depot)) {
      rebase.set(depot, abs);
      return;
    }
    const untracked = xy === "??";
    const inHead = headSet.has(rel);
    const inWorktree = untracked ? true : isRegularFile(abs);
    let action;
    if (!inHead && inWorktree) {
      action = "add";
    } else if (inHead && !inWorktree) {
      action = "delete";
    } else if (inHead && inWorktree) {
      action = "edit";
    } else {
      warnings.push(`soda: ${rel} reported by git status but neither in HEAD nor workspace; skipping.`);
      return;
    }
    let type;
    if (action === "delete") {
      type = "text";
    } else if (action === "add") {
      type = guessTypeByExtension(abs);
    } else {
      type = resolveFileType(abs);
    }
    const entry = { rel, abs, depot, action, type };
    if (action === "edit") {
      editBuffer.push(entry);
      return;
    }
    onEntry(entry);
  };
  let carry = "";
  const onText = (text) => {
    let start = 0;
    for (; ; ) {
      const nul = text.indexOf("\0", start);
      if (nul === -1) {
        break;
      }
      handle(carry + text.slice(start, nul));
      carry = "";
      start = nul + 1;
    }
    carry += text.slice(start);
  };
  const result = scopeRepoRel !== void 0 && scopeRepoRel !== "" ? await statusPorcelainV1ZScopedStream(repoRoot, [scopeRepoRel], onText) : await statusPorcelainV1ZStream(repoRoot, onText);
  if (carry.length > 0) {
    handle(carry);
  }
  if (result.status !== 0) {
    return { warnings, large: false, rebase };
  }
  if (editBuffer.length > 0) {
    const phantoms = phantomEditPaths(repoRoot, editBuffer.map((e) => e.rel));
    for (const e of editBuffer) {
      if (!phantoms.has(e.rel)) {
        onEntry(e);
      }
    }
  }
  for (const c of collisions) {
    const dirtyPath = dirtyCollisionVariant(repoRoot, c);
    warnings.push(
      `soda: index case collision at ${c.lowerKey} (${c.variants.map((v) => v.path).join(", ")}); not auto-opening. Resolve with: sd revert ${dirtyPath} -f`
    );
  }
  return { warnings, large: count > UNTRACKED_FAST_PATH_THRESHOLD, rebase };
}
function isRegularFile(abs) {
  try {
    const st = fs.lstatSync(abs);
    return st.isFile() || st.isSymbolicLink();
  } catch {
    return false;
  }
}

// src/util/pruneEmptyDirs.ts
import path4 from "node:path";
function isProtectedCleanPath(rel) {
  const normalized = rel.split("\\").join("/").replace(/\/+$/, "");
  if (normalized.length === 0) {
    return false;
  }
  const first = normalized.split("/")[0];
  return first === ".sd" || first === ".git";
}
function pruneEmptyDirs(repoRoot, removed) {
  const dirs = /* @__PURE__ */ new Set();
  for (const rel of removed) {
    let dir = path4.posix.dirname(rel.split("\\").join("/"));
    while (dir && dir !== "." && dir !== "/") {
      dirs.add(dir);
      dir = path4.posix.dirname(dir);
    }
  }
  for (const dir of [...dirs].sort((a, b) => b.length - a.length)) {
    if (isProtectedCleanPath(dir)) {
      continue;
    }
    const abs = path4.join(repoRoot, dir);
    try {
      if (fs.existsSync(abs) && fs.readdirSync(abs).length === 0) {
        fs.rmdirSync(abs);
      }
    } catch {
    }
  }
}

// src/reconcile/staleCheckout.ts
async function refreshStaleCheckout(workspaceDir, wtName, repoRoot) {
  const marker = readState(workspaceDir, wtName).staleCheckout;
  if (!marker) {
    return { refreshed: false };
  }
  const { from, to } = marker;
  const head = readHeadDirect(repoRoot).sha;
  if (head !== to) {
    await clearMarker(workspaceDir, wtName);
    return { refreshed: false };
  }
  const diff = pal.diff.nameStatusZ(from, repoRoot);
  if (diff.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect the origin worktree at ${repoRoot} to finish syncing a folded sidequest: ${diff.stderr.trim()}`
    });
  }
  if (diff.stdout.trim().length > 0) {
    const paths = diff.stdout.split("\0").filter((_, i) => i % 2 === 1).filter((p) => p.length > 0);
    throw new SodaError({
      sdMessage: `soda: the origin worktree has uncommitted changes that predate a folded sidequest (${paths.join(", ")}).`,
      hint: `A sidequest was finished from inside its own worktree and folded into this worktree's ref (now at ${to}). Commit or revert these changes, then re-run to sync the worktree to the fold.`
    });
  }
  const reset = pal.worktree.resetHard(to, repoRoot);
  if (reset.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not sync the origin worktree at ${repoRoot} to the folded sidequest commit ${to}: ${reset.stderr.trim()}`
    });
  }
  const delta = pal.diff.nameStatusZBetween(from, to, repoRoot);
  if (delta.status === 0) {
    const deletedPaths = (
      /* SAFETY: asserted as string[]. */
      []
    );
    const parts = delta.stdout.split("\0");
    for (let i = 0; i + 1 < parts.length; i += 2) {
      const status = parts[i];
      const rel = parts[i + 1];
      if (status.startsWith("D") && rel.length > 0) {
        deletedPaths.push(rel);
      }
    }
    pruneEmptyDirs(repoRoot, deletedPaths);
  }
  await clearMarker(workspaceDir, wtName);
  return { refreshed: true, from, to };
}
async function clearMarker(workspaceDir, wtName) {
  await mutateState(workspaceDir, wtName, (s) => {
    delete s.staleCheckout;
  });
}

// src/reconcile/selfHeal.ts
import path5 from "node:path";
function isInsideRepoWorkspace(absPath, workspaceDir) {
  const root = path5.resolve(workspaceDir);
  const target = path5.resolve(absPath);
  const rel = path5.relative(root, target).split("\\").join("/");
  return rel === "" || rel !== ".." && !rel.startsWith("../") && !path5.isAbsolute(rel);
}
function toSidecarOpenedRecord(clName, f) {
  return {
    clName,
    workspacePath: f.workspacePath,
    depotPath: f.depotPath,
    action: f.action
  };
}
function auditSidecarOpened(workspaceDir, wtName) {
  const state = readPending(workspaceDir, wtName);
  const records = [];
  for (const [clName, ch] of Object.entries(state.changelists)) {
    for (const f of ch.files) {
      if (isInsideRepoWorkspace(f.workspacePath, workspaceDir)) {
        records.push(toSidecarOpenedRecord(clName, f));
      }
    }
  }
  return { records };
}
async function repairSidecarOpened(workspaceDir, wtName) {
  const result = { removed: [] };
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    let changed = false;
    const now = (/* @__PURE__ */ new Date()).toISOString();
    const beforeClCount = Object.keys(state.changelists).length;
    for (const [clName, ch] of Object.entries(state.changelists)) {
      const before = ch.files.length;
      ch.files = ch.files.filter((f) => {
        if (!isInsideRepoWorkspace(f.workspacePath, workspaceDir)) {
          return true;
        }
        dropAssignments(state.chunkOwnership, f.depotPath, clName);
        result.removed.push(toSidecarOpenedRecord(clName, f));
        return false;
      });
      if (ch.files.length !== before) {
        ch.updatedAt = now;
        changed = true;
      }
    }
    pruneEmptyNamedChangelists(state);
    return changed || Object.keys(state.changelists).length !== beforeClCount;
  });
  return result;
}
async function retireConsumedOpened(workspaceDir, wtName, repoRoot, workspacePaths) {
  return repairStaleOpened(workspaceDir, wtName, repoRoot, workspacePaths);
}
async function auditStaleOpened(workspaceDir, wtName, repoRoot) {
  const state = readPending(workspaceDir, wtName);
  if (!hasAnyFiles(state)) {
    return { safe: [], unsafe: [] };
  }
  const rels = collectRels(state, repoRoot);
  if (rels.size === 0) {
    return { safe: [], unsafe: [] };
  }
  const headSha = readHeadDirect(repoRoot).sha;
  const headBlobs = headSha ? lookupBlobsAtBatch(headSha, [...rels.values()], repoRoot) : /* @__PURE__ */ new Map();
  const safe = [];
  const unsafe = [];
  for (const [clName, ch] of Object.entries(state.changelists)) {
    for (const f of ch.files) {
      const rel = rels.get(f.workspacePath);
      if (rel === void 0) {
        continue;
      }
      const headBlobSha = headBlobs.get(rel) ?? null;
      const record = toStaleOpenedRecord(clName, f);
      if (isConsumedByHead(f, rel, headBlobSha, repoRoot)) {
        safe.push(record);
      } else {
        unsafe.push(record);
      }
    }
  }
  return { safe, unsafe };
}
async function repairStaleOpened(workspaceDir, wtName, repoRoot, workspacePaths) {
  const result = { removed: [], retained: [] };
  const scope = workspacePaths ? new Set(workspacePaths.map((workspacePath) => normalizePath(workspacePath))) : void 0;
  if (scope?.size === 0) {
    return result;
  }
  if (!hasAnyFiles(readPending(workspaceDir, wtName))) {
    return result;
  }
  if (await isLockHeld(submitAtomicDir(workspaceDir, wtName), SUBMIT_LOCK_STALE_MS)) {
    return result;
  }
  const headSha = readHeadDirect(repoRoot).sha;
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const rels = collectRels(state, repoRoot, scope);
    if (rels.size === 0) {
      return false;
    }
    const headBlobs = headSha ? lookupBlobsAtBatch(headSha, [...rels.values()], repoRoot) : /* @__PURE__ */ new Map();
    let changed = false;
    const now = (/* @__PURE__ */ new Date()).toISOString();
    const beforeClCount = Object.keys(state.changelists).length;
    for (const [clName, ch] of Object.entries(state.changelists)) {
      const before = ch.files.length;
      const retained = [];
      ch.files = ch.files.filter((f) => {
        if (scope && !scope.has(normalizePath(f.workspacePath))) {
          return true;
        }
        const rel = rels.get(f.workspacePath);
        if (rel === void 0) {
          retained.push(toStaleOpenedRecord(clName, f));
          return true;
        }
        const headBlobSha = headBlobs.get(rel) ?? null;
        if (!isConsumedByHead(f, rel, headBlobSha, repoRoot)) {
          retained.push(toStaleOpenedRecord(clName, f));
          return true;
        }
        dropAssignments(state.chunkOwnership, f.depotPath, clName);
        result.removed.push(toStaleOpenedRecord(clName, f));
        return false;
      });
      if (ch.files.length !== before) {
        ch.updatedAt = now;
        changed = true;
      }
      for (const rec of retained) {
        result.retained.push(rec);
      }
    }
    pruneEmptyNamedChangelists(state);
    return changed || Object.keys(state.changelists).length !== beforeClCount;
  });
  return result;
}
function toStaleOpenedRecord(clName, f) {
  return {
    clName,
    workspacePath: f.workspacePath,
    depotPath: f.depotPath,
    action: f.action,
    haveRev: f.haveRev
  };
}
function hasAnyFiles(state) {
  return Object.values(state.changelists).some((ch) => ch.files.length > 0);
}
function collectRels(state, repoRoot, scope) {
  const rels = /* @__PURE__ */ new Map();
  for (const ch of Object.values(state.changelists)) {
    for (const f of ch.files) {
      if (scope && !scope.has(normalizePath(f.workspacePath))) {
        continue;
      }
      if (rels.has(f.workspacePath)) {
        continue;
      }
      const rel = path5.relative(repoRoot, f.workspacePath).split("\\").join("/");
      if (rel === "" || rel.startsWith("..")) {
        continue;
      }
      rels.set(f.workspacePath, rel);
    }
  }
  return rels;
}
function isConsumedByHead(f, rel, headBlobSha, repoRoot) {
  if (f.action === "delete") {
    return headBlobSha === null;
  }
  if (headBlobSha === null || !isRegularFile2(f.workspacePath)) {
    return false;
  }
  if (f.action === "edit") {
    if (!isBlobId(f.haveRev) || f.haveRev === headBlobSha) {
      return false;
    }
  }
  return worktreeBlob(f.workspacePath, rel, repoRoot) === headBlobSha;
}
function worktreeBlob(absPath, rel, repoRoot) {
  return hashObjectForPathNoWrite(fs.readFileSync(absPath), repoRoot, rel);
}
function isRegularFile2(absPath) {
  try {
    return fs.lstatSync(absPath).isFile();
  } catch {
    return false;
  }
}
function isBlobId(value) {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}

// src/workspace/unsubmitTransaction.ts
var UNSUBMIT_TRANSACTION_VERSIONS = [1, 2];
function readUnsubmitTransaction(workspaceDir, wtName) {
  const filePath = unsubmitTransactionPath(workspaceDir, wtName);
  if (!fs.existsSync(filePath)) {
    return null;
  }
  const transaction = readJsonStrict(filePath, null);
  if (transaction === null) {
    return null;
  }
  if (!UNSUBMIT_TRANSACTION_VERSIONS.includes(transaction.version)) {
    throw new Error(
      `workspace unsubmit-transaction.json is version ${transaction.version}, but this soda speaks versions ${UNSUBMIT_TRANSACTION_VERSIONS.join(" and ")}. Upgrade soda; it will not silently discard an incomplete unsubmit operation.`
    );
  }
  return transaction;
}
function unsubmitBase(transaction) {
  return transaction.version === 1 ? transaction.parent : transaction.base;
}
function unsubmitMode(transaction) {
  return transaction.version === 1 ? "single" : transaction.mode;
}
function unsubmitRemovedCommitCount(transaction) {
  return transaction.version === 1 ? 1 : transaction.removedCommits;
}
function unsubmitChangelist(transaction) {
  return transaction.changelist;
}
function writeUnsubmitTransaction(workspaceDir, wtName, transaction) {
  transaction.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
  writeJsonAtomic(unsubmitTransactionPath(workspaceDir, wtName), transaction);
}
function unsubmitPhaseAtLeast(transaction, phase) {
  const order = [
    "prepared",
    "ref-moved",
    "index-restored",
    "pending-recorded",
    "state-updated",
    "complete"
  ];
  return order.indexOf(transaction.phase) >= order.indexOf(phase);
}
function findIncompleteUnsubmitTransactions(workspaceDir) {
  const root = worktreesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  const found = [];
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) {
      continue;
    }
    const transaction = readUnsubmitTransaction(workspaceDir, entry.name);
    if (transaction && transaction.phase !== "complete") {
      found.push({ worktree: entry.name, transaction });
    }
  }
  return found;
}

// src/context.ts
import path6 from "node:path";

// src/reconcile/index.ts
async function reconcile(workspaceDir, wtName, repoRoot) {
  const head = readHeadDirect(repoRoot);
  const headSha = head.sha;
  const state = readState(workspaceDir, wtName);
  const before = state.lastKnownHEAD;
  if (before === headSha) {
    if (!state.lastReconcileAt) {
      await mutateState(workspaceDir, wtName, (s) => {
        s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
      });
    }
    return { drift: "none", before, after: headSha, message: null };
  }
  let drift = "diverged";
  let message = null;
  if (!before && headSha) {
    drift = "initial";
    message = null;
  } else if (before && headSha) {
    const [beforeIsAncOfAfter, afterIsAncOfBefore] = await Promise.all([
      isAncestorAsync(before, headSha, repoRoot),
      isAncestorAsync(headSha, before, repoRoot)
    ]);
    if (beforeIsAncOfAfter) {
      drift = "ff-advanced";
      message = null;
    } else if (afterIsAncOfBefore) {
      drift = "ff-rewound";
      message = `soda: HEAD rewound from ${before.substring(0, 7)} to ${headSha.substring(0, 7)}. Opened files may reference a future state. Review with 'sd opened' before submitting.`;
    } else {
      drift = "rewrite";
      message = `soda: HEAD diverged from ${before.substring(0, 7)} to ${headSha.substring(0, 7)} (rewrite or branch switch). Opened-file refs may be stale. Review with 'sd opened' before submitting.`;
    }
  } else if (before && !headSha) {
    drift = "rewrite";
    message = `soda: HEAD is now unborn (was ${before.substring(0, 7)}). Workspace opened files are stale.`;
  }
  await mutateState(workspaceDir, wtName, (s) => {
    s.lastKnownHEAD = headSha;
    s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return { drift, before, after: headSha, message };
}

// src/context.ts
function hasConfiguredOrigin(ctx, remote) {
  return remote !== "origin" || ctx.meta.originUrl !== null;
}
function assertUnsubmitRecoveryAccess(workspaceDir, wtName, access) {
  const incompleteUnsubmits = findIncompleteUnsubmitTransactions(workspaceDir);
  const blocked = access === "all-worktrees" ? void 0 : incompleteUnsubmits.find(({ worktree }) => access !== "current-worktree" || worktree !== wtName);
  if (blocked) {
    throw new SodaError({
      sdMessage: `soda: unsubmit operation ${blocked.transaction.operationId} is incomplete in worktree ${blocked.worktree} at phase ${blocked.transaction.phase}.`,
      hint: "Run 'sd recovery scan' to inspect it, then run 'sd unsubmit' to resume."
    });
  }
}
async function buildContext(opts) {
  const mutate = opts.mutate !== false;
  const repoRoot = findRepoRoot(opts.globals.workingDir ?? opts.cwd);
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const meta = readMeta(workspaceDir);
  if (!meta) {
    throw notInitialized(repoRoot);
  }
  assertUnsubmitRecoveryAccess(workspaceDir, wtName, opts.unsubmitRecoveryAccess);
  if (mutate) {
    ensureSdExcluded(repoRoot);
    ensureRepoLayout(workspaceDir, wtName);
  }
  const interlock = inspectGitInterlock(repoRoot);
  if (!interlock.healthy && !interlock.developerDisabled) {
    installGitInterlock(repoRoot);
  }
  const head = readHeadDirect(repoRoot);
  const staleCheckoutRefresh = opts.refreshStaleCheckout === false ? { refreshed: false } : await refreshStaleCheckout(workspaceDir, wtName, repoRoot);
  const reconcileReport = mutate ? await reconcile(workspaceDir, wtName, repoRoot) : { drift: "none", before: head.sha ?? null, after: head.sha ?? null, message: null };
  const staleOpenedRepair = mutate ? await retireConsumedOpened(workspaceDir, wtName, repoRoot, opts.staleOpenedWorkspacePaths) : { removed: [], retained: [] };
  if (mutate) {
    if (opts.knownOpenedTargets) {
      await autoDiscoverUnknownPending(workspaceDir, wtName, repoRoot);
      opts.globals.perf?.recordEvent("runtime:auto-discovery", opts.knownOpenedTargets);
    } else {
      await autoDiscoverPending(workspaceDir, wtName, repoRoot);
    }
    opts.globals.undoWorktreeRecorder?.settle();
  }
  return {
    repoRoot,
    workspaceDir,
    wtName,
    meta,
    globals: opts.globals,
    homeDir: (opts.globals.host ?? productionHost).homeDir(),
    staleCheckoutRefresh,
    reconcileReport,
    staleOpenedRepair
  };
}
function buildGlobalContext(opts) {
  const cwd = opts.globals.workingDir ?? opts.cwd;
  let repoRoot = null;
  let mainRepoRoot = null;
  let wtName = null;
  try {
    repoRoot = findRepoRoot(cwd);
    mainRepoRoot = path6.dirname(mainGitDir(repoRoot));
    wtName = worktreeName(repoRoot);
  } catch {
    repoRoot = null;
  }
  return { cwd, globals: opts.globals, repoRoot, mainRepoRoot, wtName, homeDir: (opts.globals.host ?? productionHost).homeDir() };
}

// src/workspace/carryJournal.ts
var CARRY_JOURNAL_VERSION = 1;
function readCarryJournal(workspaceDir, wtName) {
  const p = carryJournalPath(workspaceDir, wtName);
  if (!fs.existsSync(p)) {
    return null;
  }
  const journal = (
    /* SAFETY: asserted as CarryJournal. */
    JSON.parse(fs.readFileSync(p, "utf8"))
  );
  if (journal.version !== CARRY_JOURNAL_VERSION) {
    throw new Error(
      `workspace carry-journal.json is version ${journal.version}, but this soda speaks version ${CARRY_JOURNAL_VERSION}. Upgrade soda; it will not silently drop an in-flight carry.`
    );
  }
  return journal;
}
function writeCarryJournal(workspaceDir, wtName, files) {
  writeJsonAtomic(carryJournalPath(workspaceDir, wtName), { version: CARRY_JOURNAL_VERSION, files });
}
function deleteCarryJournal(workspaceDir, wtName) {
  fs.rmSync(carryJournalPath(workspaceDir, wtName), { force: true });
}
function carryJournalExists(workspaceDir, wtName) {
  return fs.existsSync(carryJournalPath(workspaceDir, wtName));
}
function assertNoCarryJournal(workspaceDir, wtName, action) {
  if (carryJournalExists(workspaceDir, wtName)) {
    throw new SodaError({
      sdMessage: "soda: a previous pull was interrupted with carried work not yet recorded.",
      hint: `Run 'sd pull' to recover the in-flight edit before ${action}.`
    });
  }
}
function withCarryGuard(workspaceDir, wtName, fn) {
  return withLock(carryGuardDir(workspaceDir, wtName), fn);
}
function withUnsubmitGuard(workspaceDir, fn) {
  if (isRealHostFs()) {
    return withIndependentHeartbeatLock(unsubmitGuardDir(workspaceDir), fn);
  }
  return withLock(unsubmitGuardDir(workspaceDir), fn);
}
function guardedMutation(workspaceDir, wtName, action, fn) {
  return withCarryGuard(workspaceDir, wtName, async () => {
    assertNoCarryJournal(workspaceDir, wtName, action);
    return fn();
  });
}

// src/journal/log.ts
import { join } from "node:path";

// src/journal/limits.ts
var RING_MAX_BYTES = 64 * 1024 * 1024;
var SEGMENT_MAX_BYTES = 4 * 1024 * 1024;
var OUTPUT_PREVIEW_CAP_BYTES = 32 * 1024;

// src/journal/log.ts
var INITIAL_SEGMENT = "0000000001.ndjson";
function appendRecord(dir, record, limits) {
  try {
    fs.mkdirSync(dir, { recursive: true });
    const resolvedLimits = resolveLimits(limits);
    const line = `${JSON.stringify(capForPersist(record, resolvedLimits))}
`;
    const lineBytes = Buffer.byteLength(line, "utf8");
    const active = listSegments(dir).at(-1);
    const activeName = active === void 0 || active.bytes + lineBytes > resolvedLimits.SEGMENT_MAX_BYTES ? nextSegmentName(active?.name) : active.name;
    fs.appendFileSync(join(dir, activeName), line, "utf8");
    evictOldSegments(dir, resolvedLimits);
  } catch {
  }
}
function capForPersist(record, limits) {
  if (record.type !== "end" || record.outputPreview === void 0) {
    return record;
  }
  return {
    ...record,
    outputPreview: truncateUtf8(record.outputPreview, limits.OUTPUT_PREVIEW_CAP_BYTES)
  };
}
function truncateUtf8(s, maxBytes) {
  if (maxBytes <= 0) {
    return "";
  }
  let bytes = 0;
  let result = "";
  for (const char of s) {
    const charBytes = Buffer.byteLength(char, "utf8");
    if (bytes + charBytes > maxBytes) {
      break;
    }
    bytes += charBytes;
    result += char;
  }
  return result;
}
function readRecords(dir, limit) {
  if (limit !== void 0 && limit <= 0) {
    return [];
  }
  try {
    const records = [];
    for (const segment of listSegments(dir).reverse()) {
      const lines = fs.readFileSync(segment.path, "utf8").split(/\r?\n/).filter(Boolean);
      for (const line of lines.reverse()) {
        try {
          records.push(
            /* SAFETY: asserted as JournalRecord. */
            JSON.parse(line)
          );
          if (limit !== void 0 && records.length >= limit) {
            return records;
          }
        } catch {
        }
      }
    }
    return records;
  } catch {
    return [];
  }
}
function resolveLimits(limits) {
  return {
    RING_MAX_BYTES: limits?.RING_MAX_BYTES ?? RING_MAX_BYTES,
    SEGMENT_MAX_BYTES: limits?.SEGMENT_MAX_BYTES ?? SEGMENT_MAX_BYTES,
    OUTPUT_PREVIEW_CAP_BYTES: limits?.OUTPUT_PREVIEW_CAP_BYTES ?? OUTPUT_PREVIEW_CAP_BYTES
  };
}
function listSegments(dir) {
  try {
    return fs.readdirSync(dir).filter((name) => name.endsWith(".ndjson")).sort().flatMap((name) => {
      try {
        const path12 = join(dir, name);
        const stat = fs.statSync(path12);
        return stat.isFile() ? [{ name, path: path12, bytes: stat.size }] : [];
      } catch {
        return [];
      }
    });
  } catch {
    return [];
  }
}
function nextSegmentName(activeName) {
  if (activeName === void 0) {
    return INITIAL_SEGMENT;
  }
  const activeCounter = Number.parseInt(activeName.slice(0, activeName.indexOf(".")), 10);
  const nextCounter = Number.isFinite(activeCounter) ? activeCounter + 1 : 1;
  return `${String(nextCounter).padStart(10, "0")}.ndjson`;
}
function evictOldSegments(dir, limits) {
  try {
    let segments = listSegments(dir);
    const activeName = segments.at(-1)?.name;
    let totalBytes = segments.reduce((total, segment) => total + segment.bytes, 0);
    for (const segment of segments) {
      if (totalBytes <= limits.RING_MAX_BYTES || segment.name === activeName) {
        continue;
      }
      try {
        fs.unlinkSync(segment.path);
        totalBytes -= segment.bytes;
      } catch {
      }
      segments = listSegments(dir);
      if (segments.length <= 1) {
        break;
      }
    }
  } catch {
  }
}

// src/config/resolver.ts
import path7 from "node:path";

// src/config/repoDefaults.ts
function normalizeRepoUri(uri) {
  const trimmed = uri.trim();
  if (/^[a-zA-Z]:[\\/]/.test(trimmed) || trimmed.startsWith("/") || trimmed.startsWith("\\\\")) {
    return normalizeLocalPath(trimmed);
  }
  const scpLike = trimmed.match(/^(?:[^@]+@)?([^:]+):(.+)$/);
  if (scpLike && !trimmed.includes("://")) {
    return normalizeHostAndPath(scpLike[1], scpLike[2].split("/"));
  }
  try {
    const parsed = new URL(trimmed);
    return normalizeHostAndPath(parsed.hostname, parsed.pathname.split("/"));
  } catch {
    const parts = trimmed.replace(/\\/g, "/").split("/");
    const host = parts.shift() ?? "";
    return normalizeHostAndPath(host, parts);
  }
}
function matchRepoDefaults(entries, repoUri) {
  if (!entries || entries.length === 0) {
    return {};
  }
  const repo = normalizeRepoUri(repoUri);
  const merged = {};
  for (const entry of matchingRepoDefaults(entries, repo)) {
    Object.assign(merged, entry.values);
  }
  return merged;
}
function matchingRepoDefaults(entries, repoUri) {
  if (!entries || entries.length === 0) {
    return [];
  }
  const repo = normalizeRepoUri(repoUri);
  return entries.filter((entry) => matchesRepoPattern(normalizeRepoUri(entry.match), repo));
}
function matchesRepoPattern(pattern, repo) {
  const patternSegments = pattern.split("/");
  const repoSegments = repo.split("/");
  if (patternSegments.length !== repoSegments.length) {
    return false;
  }
  return patternSegments.every((segment, index) => segment === "*" || segment === repoSegments[index]);
}
function normalizeHostAndPath(host, rawSegments) {
  const normalizedHost = host.toLowerCase();
  let segments = rawSegments.map((segment) => segment.trim()).filter(Boolean);
  let comparableHost = normalizedHost;
  if (comparableHost === "ssh.dev.azure.com" && segments[0] === "v3") {
    comparableHost = "dev.azure.com";
    segments = segments.slice(1);
  }
  if (comparableHost === "dev.azure.com") {
    segments = segments.filter((segment) => segment !== "_git");
  }
  const last = segments.at(-1);
  if (last?.endsWith(".git")) {
    segments = [...segments.slice(0, -1), last.slice(0, -4)];
  }
  return [comparableHost, ...segments].join("/");
}
function normalizeLocalPath(value) {
  const normalized = value.replace(/\\/g, "/").replace(/\/+/g, "/");
  return normalized.endsWith(".git") ? normalized.slice(0, -4) : normalized;
}

// src/config/resolver.ts
var ConfigResolver = class {
  repoRoot;
  workspaceDir;
  profileRoot;
  cliOverrides;
  constructor(opts = {}) {
    this.repoRoot = opts.repoRoot;
    this.workspaceDir = opts.workspaceDir;
    this.profileRoot = opts.profileRoot ?? profileDir(opts.homeDir);
    this.cliOverrides = opts.cliOverrides ?? {};
  }
  pathFor(scope) {
    if (scope === "profile") {
      return path7.join(this.profileRoot, "config.json");
    }
    if (!this.workspaceDir) {
      throw new SodaError({
        sdMessage: "soda: workspace config requires a git repository.",
        hint: "Run from inside a repo, or pass -p for user-level config."
      });
    }
    return workspaceConfigPath(this.workspaceDir);
  }
  resolve(key) {
    if (key === "grits.enabled") {
      const profile2 = this.valueFromScope("profile", key);
      if (profile2) {
        return profile2;
      }
      return { key, value: CONFIG_DEFAULTS[key], sourceType: "default", sourcePath: "", scope: "default" };
    }
    const override = this.cliOverrides[key];
    if (override !== void 0) {
      return { key, value: override, sourceType: "cli", sourcePath: "", scope: "cli" };
    }
    const workspace = this.valueFromScope("workspace", key);
    if (workspace) {
      return workspace;
    }
    const profile = this.valueFromScope("profile", key);
    if (profile) {
      return profile;
    }
    const bootstrapped = this.valueFromGit(key);
    if (bootstrapped) {
      return bootstrapped;
    }
    const defaults = CONFIG_DEFAULTS;
    const def = defaults[key];
    if (def !== void 0) {
      return { key, value: def, sourceType: "default", sourcePath: "", scope: "default" };
    }
    return null;
  }
  listEffective() {
    return CONFIG_KEYS.flatMap((key) => {
      const entry = this.resolve(key);
      return entry ? [entry] : [];
    });
  }
  listScope(scope) {
    const p = this.pathFor(scope);
    const config = readConfigFile(p);
    return CONFIG_KEYS.flatMap((key) => {
      if (scope === "workspace" && key === "grits.enabled") {
        return [];
      }
      const value = configValue(config, key);
      return value === void 0 ? [] : [{ key, value, sourceType: scope, sourcePath: p, scope }];
    });
  }
  getScope(scope, key) {
    if (scope === "workspace" && key === "grits.enabled") {
      return null;
    }
    return this.valueFromScope(scope, key);
  }
  async set(scope, key, value) {
    if (value.trim().length === 0) {
      throw new SodaError({ sdMessage: `soda: config key ${key} cannot be empty.` });
    }
    if (key === "grits.enabled" && scope !== "profile") {
      throw new SodaError({
        sdMessage: "soda: config key grits.enabled is profile-only.",
        hint: "Pass -p to update ~/.sd/config.json."
      });
    }
    if ((key === "grits.enabled" || key === "sidequest.enabled") && value !== "true" && value !== "false") {
      throw new SodaError({ sdMessage: `soda: config key ${key} must be true or false.` });
    }
    await this.mutate(scope, (config) => setConfigValue(config, key, value));
    return { key, value, sourceType: scope, sourcePath: this.pathFor(scope), scope };
  }
  async unset(scope, key) {
    if (key === "grits.enabled" && scope !== "profile") {
      throw new SodaError({
        sdMessage: "soda: config key grits.enabled is profile-only.",
        hint: "Pass -p to update ~/.sd/config.json."
      });
    }
    await this.mutate(scope, (config) => unsetConfigValue(config, key));
  }
  listRepoDefaults() {
    const sourcePath = this.pathFor("profile");
    const config = readConfigFile(sourcePath);
    return (config.repoDefaults ?? []).flatMap(
      (entry) => Object.entries(entry.values).map(([key, value]) => ({
        match: entry.match,
        key: (
          /* SAFETY: asserted as RepoDefaultConfigKey. */
          key
        ),
        value,
        scope: "profile",
        sourcePath
      }))
    );
  }
  async setRepoDefault(match, key, value) {
    const repoDefaultKey = parseRepoDefaultConfigKey(key);
    if (match.trim().length === 0) {
      throw new SodaError({ sdMessage: "soda: repo default match cannot be empty." });
    }
    if (value.trim().length === 0) {
      throw new SodaError({ sdMessage: `soda: repo default ${repoDefaultKey} cannot be empty.` });
    }
    await this.mutate("profile", (config) => {
      const repoDefaults = cloneRepoDefaults(config.repoDefaults);
      let entry = repoDefaults.find((candidate) => candidate.match === match);
      if (!entry) {
        entry = { match, values: {} };
        repoDefaults.push(entry);
      }
      entry.values[repoDefaultKey] = value;
      return { ...config, repoDefaults };
    });
    return { match, key: repoDefaultKey, value, scope: "profile", sourcePath: this.pathFor("profile") };
  }
  async unsetRepoDefault(match, key) {
    const repoDefaultKey = parseRepoDefaultConfigKey(key);
    const sourcePath = this.pathFor("profile");
    await this.mutate("profile", (config) => {
      const repoDefaults = cloneRepoDefaults(config.repoDefaults);
      const entry = repoDefaults.find((candidate) => candidate.match === match);
      if (entry) {
        delete entry.values[repoDefaultKey];
      }
      return withRepoDefaults(config, repoDefaults);
    });
    return { match, key: repoDefaultKey, value: "", scope: "profile", sourcePath };
  }
  async removeRepoDefault(match) {
    const sourcePath = this.pathFor("profile");
    await this.mutate("profile", (config) => withRepoDefaults(config, cloneRepoDefaults(config.repoDefaults).filter((entry) => entry.match !== match)));
    return { match, action: "removed", scope: "profile", sourcePath };
  }
  async applyRepoDefaults(repoUri, dryRun) {
    if (!repoUri || !this.workspaceDir) {
      return [];
    }
    const profileConfig = readConfigFile(this.pathFor("profile"));
    const merged = /* @__PURE__ */ new Map();
    for (const entry of matchingRepoDefaults(profileConfig.repoDefaults, repoUri)) {
      for (const key of REPO_DEFAULT_CONFIG_KEYS) {
        const value = entry.values[key];
        if (value !== void 0) {
          merged.set(key, { match: entry.match, value });
        }
      }
    }
    const workspacePath = this.pathFor("workspace");
    let next = readConfigFile(workspacePath);
    const records = [];
    for (const key of REPO_DEFAULT_CONFIG_KEYS) {
      const candidate = merged.get(key);
      if (!candidate) {
        continue;
      }
      const existing = configValue(next, key);
      if (existing !== void 0) {
        records.push({ match: candidate.match, key, value: candidate.value, action: "skip-existing", scope: "workspace", sourcePath: workspacePath });
        continue;
      }
      records.push({
        match: candidate.match,
        key,
        value: candidate.value,
        action: dryRun ? "would-apply" : "applied",
        scope: "workspace",
        sourcePath: workspacePath
      });
      if (!dryRun) {
        next = setConfigValue(next, key, candidate.value);
      }
    }
    if (!dryRun && records.some((record) => record.action === "applied")) {
      writeConfigFile(workspacePath, next);
    }
    return records;
  }
  async migrateGit(scope) {
    const imports = [];
    for (const key of CONFIG_KEYS) {
      const value = this.gitBootstrapValue(key);
      if (value) {
        imports.push([key, value]);
      }
    }
    await this.mutate(scope, (config) => {
      let next = config;
      for (const [key, value] of imports) {
        next = setConfigValue(next, key, value);
      }
      return next;
    });
    const sourcePath = this.pathFor(scope);
    return imports.map(([key, value]) => ({ key, value, sourceType: scope, sourcePath, scope }));
  }
  async materializeRepoDefaults(repoUri) {
    if (!repoUri || !this.workspaceDir) {
      return [];
    }
    const profileConfig = readConfigFile(this.pathFor("profile"));
    const defaults = matchRepoDefaults(profileConfig.repoDefaults, repoUri);
    const imports = (
      /* SAFETY: asserted as Array<[RepoDefaultConfigKey, string]>. */
      Object.entries(defaults)
    );
    if (imports.length === 0) {
      return [];
    }
    const applied = [];
    const workspacePath = this.pathFor("workspace");
    let next = readConfigFile(workspacePath);
    for (const [key, value] of imports) {
      if (configValue(next, key) !== void 0) {
        continue;
      }
      next = setConfigValue(next, key, value);
      applied.push({ key, value, sourceType: "workspace", sourcePath: workspacePath, scope: "workspace" });
    }
    if (applied.length > 0) {
      writeConfigFile(workspacePath, next);
    }
    return applied;
  }
  gitConfigArgs() {
    const args = [];
    for (const key of ["user.name", "user.email"]) {
      const entry = this.resolve(key);
      if (entry && entry.sourceType !== "default") {
        args.push("-c", `${key}=${entry.value}`);
      }
    }
    return args;
  }
  async mutate(scope, fn) {
    const dir = scope === "profile" ? this.profileRoot : this.workspaceDir;
    if (!dir) {
      throw new SodaError({
        sdMessage: "soda: workspace config requires a git repository.",
        hint: "Run from inside a repo, or pass -p for user-level config."
      });
    }
    await withLock(dir, async () => {
      const p = this.pathFor(scope);
      const cur = readConfigFile(p);
      writeConfigFile(p, fn(cur));
    });
  }
  valueFromScope(scope, key) {
    if (scope === "workspace" && !this.workspaceDir) {
      return null;
    }
    const p = this.pathFor(scope);
    const value = configValue(readConfigFile(p), key);
    if (value === void 0) {
      return null;
    }
    return { key, value, sourceType: scope, sourcePath: p, scope };
  }
  valueFromGit(key) {
    const bootstrapped = this.gitBootstrap(key);
    if (!bootstrapped) {
      return null;
    }
    return { key, value: bootstrapped.value, sourceType: "git", sourcePath: bootstrapped.sourcePath, scope: "git" };
  }
  gitBootstrapValue(key) {
    return this.gitBootstrap(key)?.value ?? "";
  }
  gitBootstrap(key) {
    if (!this.repoRoot) {
      return null;
    }
    const gitKey = key === "pack.client" ? "soda.client" : key;
    const entry = bootstrapConfigEntry(this.repoRoot, gitKey);
    if (!entry) {
      return null;
    }
    if (entry.value.trim().length === 0) {
      return null;
    }
    return { value: entry.value, sourcePath: entry.sourcePath };
  }
};
function parseConfigKey(raw) {
  if (isConfigKey(raw)) {
    return raw;
  }
  throw new SodaError({
    sdMessage: `soda: unknown config key "${raw}".`,
    hint: `Known keys: ${CONFIG_KEYS.join(", ")}.`
  });
}
function parseRepoDefaultConfigKey(raw) {
  if (isRepoDefaultConfigKey(raw)) {
    return raw;
  }
  throw new SodaError({
    sdMessage: `soda: repo defaults cannot set "${raw}".`,
    hint: `Allowed repo default keys: ${REPO_DEFAULT_CONFIG_KEYS.join(", ")}.`
  });
}
function readConfigFile(p) {
  if (!fs.existsSync(p)) {
    return emptyConfig();
  }
  let raw;
  try {
    raw = fs.readFileSync(p, "utf8");
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: config file ${p} could not be read: ${/* SAFETY: asserted as Error. */
      err.message}.`,
      hint: "Fix the file permissions and retry."
    });
  }
  try {
    return parseConfigFile(JSON.parse(raw), p);
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: config file ${p} is invalid: ${/* SAFETY: asserted as Error. */
      err.message}`,
      hint: "Fix the JSON config before re-running soda."
    });
  }
}
function writeConfigFile(p, config) {
  ensureDir(path7.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(config, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}
function cloneRepoDefaults(entries) {
  return (entries ?? []).map((entry) => ({ match: entry.match, values: { ...entry.values } }));
}
function withRepoDefaults(config, repoDefaults) {
  const kept = repoDefaults.filter((entry) => Object.keys(entry.values).length > 0);
  const next = { ...config };
  if (kept.length === 0) {
    delete next.repoDefaults;
  } else {
    next.repoDefaults = kept;
  }
  return next;
}

// src/journal/undo.ts
import crypto2 from "node:crypto";

// src/platform/atomicWrite.ts
import path8 from "node:path";
var DEFAULT_MAX_RENAME_ATTEMPTS = 3;
var MAX_RENAME_ATTEMPTS = 5;
var TRANSIENT_RENAME_CODES = /* @__PURE__ */ new Set(["EACCES", "EBUSY", "EPERM"]);
function atomicWriteFileSync(targetPath, data, options = {}) {
  const maxRenameAttempts = options.maxRenameAttempts ?? DEFAULT_MAX_RENAME_ATTEMPTS;
  if (!Number.isInteger(maxRenameAttempts) || maxRenameAttempts < 1 || maxRenameAttempts > MAX_RENAME_ATTEMPTS) {
    throw new Error(`maxRenameAttempts must be an integer from 1 to ${MAX_RENAME_ATTEMPTS}`);
  }
  fs.mkdirSync(path8.dirname(targetPath), { recursive: true });
  const tempPath = `${targetPath}.tmp.${process.pid}.${Date.now()}`;
  try {
    fs.writeFileSync(tempPath, data, { flush: true });
    for (let attempt = 1; attempt <= maxRenameAttempts; attempt += 1) {
      try {
        fs.renameSync(tempPath, targetPath);
        return;
      } catch (error) {
        const code = (
          /* SAFETY: asserted as NodeJS.ErrnoException. */
          error.code
        );
        if (!code || !TRANSIENT_RENAME_CODES.has(code) || attempt === maxRenameAttempts) {
          throw error;
        }
      }
    }
  } finally {
    fs.rmSync(tempPath, { force: true });
  }
}

// src/journal/undo.ts
import path10 from "node:path";

// src/journal/readOnlyCommands.ts
var READ_ONLY_COMMANDS = [
  "annotate",
  "chunks",
  "conflicts",
  "describe",
  "filelog",
  "files",
  "history",
  "labels",
  "materialize",
  "print"
];

// src/workspace/undoBarrier.ts
var import_proper_lockfile = __toESM(require_proper_lockfile(), 1);
import path9 from "node:path";
var LOCK_STALE_MS = 3e4;
function withUndoWriterLease(workspaceDir, fn) {
  const release = acquire(workspaceDir);
  try {
    return fn();
  } finally {
    release();
  }
}
async function withUndoWriterLeaseAsync(workspaceDir, fn) {
  const release = acquire(workspaceDir);
  try {
    return await fn();
  } finally {
    release();
  }
}
function tryWithUndoWriterLease(workspaceDir, fn) {
  let release = null;
  try {
    release = acquire(workspaceDir);
  } catch (error) {
    if (
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      error.code === "ELOCKED"
    ) {
      return { acquired: false };
    }
    throw error;
  }
  try {
    return { acquired: true, value: fn() };
  } finally {
    release();
  }
}
function acquire(workspaceDir) {
  const lockDir = path9.join(workspaceDir, "journal", "undo", "writer-gc-lease");
  fs.mkdirSync(lockDir, { recursive: true });
  const target = path9.join(lockDir, ".lock");
  if (!fs.existsSync(target)) {
    fs.writeFileSync(target, "");
  }
  const options = (
    /* SAFETY: asserted as Parameters<typeof lockfile.lockSync>[1]. */
    {
      stale: LOCK_STALE_MS,
      fs: getHostFs()
    }
  );
  return import_proper_lockfile.default.lockSync(target, options);
}

// src/config/undoRetention.ts
var DEFAULT_UNDO_RETENTION = {
  maxEntries: 50,
  maxBytes: 1024 * 1024 * 1024,
  minEntries: 10
};
function undoRetentionFromConfig(get) {
  return {
    maxEntries: positiveInteger(getConfigValue(get, "journal.undo.maxEntries")) ?? DEFAULT_UNDO_RETENTION.maxEntries,
    maxBytes: positiveInteger(getConfigValue(get, "journal.undo.maxBytes")) ?? DEFAULT_UNDO_RETENTION.maxBytes,
    minEntries: positiveInteger(getConfigValue(get, "journal.undo.minEntries")) ?? DEFAULT_UNDO_RETENTION.minEntries
  };
}
function getConfigValue(get, key) {
  try {
    return get(key);
  } catch {
    return void 0;
  }
}
function positiveInteger(value) {
  if (value === void 0) {
    return void 0;
  }
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    return void 0;
  }
  return parsed;
}

// src/journal/undo.ts
var INDEX_VERSION = 1;
var SNAPSHOT_VERSION = 1;
var MANIFEST = "manifest.json";
var SIDEQUESTS = "sidequests.json";
var WORKSPACE_PREFIX = "workspace/";
var WORKTREE_PREFIX = "worktree/";
var SNAPSHOT_PREFIX = "undo/snapshots";
var HISTORY_PATH = "undo/history.json";
var NON_UNDOABLE_COMMANDS = new Map([
  ["undo", "undo manages the undo stack directly"],
  ["redo", "redo manages the undo stack directly"],
  ["unsubmit", "unsubmit is a recovery history rewrite with its own durable transaction and recovery ref"],
  ["opened", "opened manages the undo stack directly"],
  ["vdiff", "vdiff is a non-undoable visual inspection surface"],
  ["sidequest", "sidequest worktree orchestration is a separate lifecycle workflow"],
  ...READ_ONLY_COMMANDS.map((command) => [command, `${command} is a non-undoable read-only command`])
]);
var NON_UNDOABLE_WORKSPACE_ENTRIES = /* @__PURE__ */ new Set([
  "journal",
  "carry-guard",
  "unsubmit-guard",
  "git-hooks",
  "vdiff",
  "meta.json",
  "repo-id",
  ".lock",
  "state.json"
]);
function isStreamCompactArgv(argv) {
  return argv.includes("-c") || argv.includes("--compact");
}
function isUndoCaptureIntentionallySkipped(command, argv = []) {
  if (command === "stream" && isStreamCompactArgv(argv)) {
    return true;
  }
  return NON_UNDOABLE_COMMANDS.has(command);
}
function capturesDurableWorkspaceOnly(command) {
  return command === "submit" || command === "revert";
}
function nonUndoableCommandReason(command, argv = []) {
  if (command === "stream" && isStreamCompactArgv(argv)) {
    return "stream compact/--compact is a recovery history rewrite with its own recovery ref";
  }
  return NON_UNDOABLE_COMMANDS.get(command) ?? `${command} is non-undoable`;
}
function isNoopStreamInspection(command, beforeStateInfo, ctx) {
  return command === "stream" && beforeStateInfo !== void 0 && beforeStateInfo === snapshotStateInfo(ctx);
}
function cleanupEventSnapshots(ctx, eventId) {
  const snapshotRoot = path10.join(journalDir(ctx.workspaceDir), SNAPSHOT_PREFIX);
  fs.rmSync(path10.join(snapshotRoot, `${eventId}-before`), { recursive: true, force: true });
  fs.rmSync(path10.join(snapshotRoot, `${eventId}-after`), { recursive: true, force: true });
  fs.rmSync(path10.join(snapshotRoot, `${eventId}-current`), { recursive: true, force: true });
}
function beginUndoCapture(ctx, command, argv, eventId) {
  if (isUndoCaptureIntentionallySkipped(command, argv)) {
    return { eligible: false, reason: nonUndoableCommandReason(command, argv) };
  }
  try {
    const before = writeUndoSnapshot(ctx, eventId, "before", [], command);
    return {
      eligible: true,
      before,
      stateInfo: snapshotStateInfo(ctx),
      semanticFingerprint: semanticFingerprint(ctx, command)
    };
  } catch (err) {
    cleanupEventSnapshots(ctx, eventId);
    return { eligible: false, reason: err instanceof Error ? err.message : String(err) };
  }
}
function finishUndoCapture(ctx, eventId, command, argv, worktree, status, handle, extraWorktreeRels = [], settle = { rewritten: false }) {
  if (isUndoCaptureIntentionallySkipped(command, argv)) {
    return { eligible: false, reason: nonUndoableCommandReason(command, argv) };
  }
  if (!handle?.eligible || !handle.before) {
    return { eligible: false, reason: handle?.reason ?? "undo capture was not started" };
  }
  try {
    if (settle.failure !== void 0) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: settle.failure };
    }
    if (isNoopStreamInspection(command, handle.stateInfo, ctx)) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "read-only no-op stream inspection" };
    }
    if (extraWorktreeRels.length === 0 && !settle.rewritten && handle.semanticFingerprint === semanticFingerprint(ctx, command)) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "no undo record because semantic state did not change" };
    }
    const before = extraWorktreeRels.length > 0 || settle.rewritten ? rehashBeforeSnapshot(ctx, eventId, handle.stateInfo) : handle.before;
    if (computeCurrentStateHash(ctx, extraWorktreeRels, command) === before.stateHash) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "no undo record because state did not change" };
    }
    const restoreOnlyWorktreeRels = command === "submit" && status === "ok" ? pendingWorktreeRelsFromSnapshot(ctx, before.file) : void 0;
    const after = writeUndoSnapshot(
      ctx,
      eventId,
      "after",
      extraWorktreeRels,
      command,
      {
        restoreOnlyWorktreePayload: command === "submit" && status === "ok",
        restoreOnlyWorktreeRels
      }
    );
    if (after.stateHash === before.stateHash) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "no undo record because state did not change" };
    }
    const retention = resolveUndoRetention(ctx);
    let cleanupReason;
    withUndoWriterLease(ctx.workspaceDir, () => {
      const history = readUndoHistory(ctx.workspaceDir);
      discardRedoRetainingStashes(ctx, history, retention);
      const historyEntry = {
        eventId,
        command,
        argv,
        worktree,
        status,
        recordedAt: (/* @__PURE__ */ new Date()).toISOString(),
        before,
        after
      };
      if (extraWorktreeRels.length > 0) {
        historyEntry.worktreeExtra = [...extraWorktreeRels];
      }
      cleanupReason = enterUndoHistory(ctx, history, historyEntry, retention);
    });
    const result = { eligible: true, snapshot: after };
    if (cleanupReason) {
      result.reason = cleanupReason;
    }
    return result;
  } catch (err) {
    cleanupEventSnapshots(ctx, eventId);
    return { eligible: false, reason: err instanceof Error ? err.message : String(err) };
  }
}
function undoHistoryPath(workspaceDir) {
  return path10.join(journalDir(workspaceDir), HISTORY_PATH);
}
function readUndoHistory(workspaceDir) {
  const p = undoHistoryPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return emptyHistory();
  }
  const parsed = (
    /* SAFETY: asserted as UndoHistory. */
    JSON.parse(fs.readFileSync(p, "utf8"))
  );
  if (parsed.version !== INDEX_VERSION) {
    throw new SodaError({ sdMessage: `soda: undo history version ${parsed.version} is not supported.` });
  }
  return parsed;
}
function scanUndoHygiene(workspaceDir, options = {}) {
  return inspectUndoHygiene(workspaceDir, options).scan;
}
function reclaimUndoHygiene(workspaceDir, options = {}) {
  const attempt = tryWithUndoWriterLease(workspaceDir, () => {
    const inspection = inspectUndoHygiene(workspaceDir, options);
    let removedObjects = 0;
    let reclaimedBytes = 0;
    const errors = [];
    const pump = makeUndoProgress(options.onProgress, "cleanup", inspection.candidates.length);
    let processed = 0;
    for (const candidate of inspection.candidates) {
      try {
        const bytes = candidate.kind === "snapshot-dir" ? removeTreeAndCount(candidate.path) : fileByteSize(candidate.path);
        if (candidate.kind !== "snapshot-dir") {
          fs.rmSync(candidate.path, { force: true });
        }
        removedObjects += 1;
        reclaimedBytes += bytes;
      } catch (err) {
        errors.push(`${candidate.path}: ${err instanceof Error ? err.message : String(err)}`);
      }
      processed += 1;
      pump(processed);
    }
    pump(processed, true);
    return {
      acquired: true,
      scan: inspection.scan,
      removedObjects,
      reclaimedBytes,
      errors
    };
  });
  if (attempt.acquired) {
    return attempt.value;
  }
  return {
    acquired: false,
    scan: scanUndoHygiene(workspaceDir, options),
    removedObjects: 0,
    reclaimedBytes: 0,
    errors: []
  };
}
function inspectUndoHygiene(workspaceDir, options) {
  const nowMs = options.nowMs ?? Date.now();
  const graceMs = options.graceMs ?? 5 * 6e4;
  if (![nowMs, graceMs].every((value) => Number.isFinite(value) && value >= 0)) {
    throw new Error("undo hygiene nowMs and graceMs must be finite non-negative numbers");
  }
  const result = {
    graceMs,
    orphanSnapshotDirs: 0,
    pendingOrphanSnapshotDirs: 0,
    staleTempFiles: 0,
    pendingTempFiles: 0
  };
  const candidates = [];
  const history = readUndoHistory(workspaceDir);
  const reachable = /* @__PURE__ */ new Set();
  for (const operation of [...history.undo, ...history.redo]) {
    reachable.add(path10.basename(operation.before.rel));
    reachable.add(path10.basename(operation.after.rel));
    if (operation.stash) {
      reachable.add(path10.basename(operation.stash.rel));
    }
  }
  for (const entry of history.stashes ?? []) {
    reachable.add(path10.basename(entry.stash.rel));
  }
  const undoDir = path10.dirname(undoHistoryPath(workspaceDir));
  const snapshotRoot = path10.join(undoDir, "snapshots");
  const snapshotEntries2 = fs.existsSync(snapshotRoot) ? fs.readdirSync(snapshotRoot, { withFileTypes: true }) : [];
  const undoEntries = fs.existsSync(undoDir) ? fs.readdirSync(undoDir, { withFileTypes: true }) : [];
  const pump = makeUndoProgress(options.onProgress, "scan", snapshotEntries2.length + undoEntries.length);
  let scanned = 0;
  for (const entry of snapshotEntries2) {
    scanned += 1;
    pump(scanned);
    if (!entry.isDirectory() || reachable.has(entry.name)) {
      continue;
    }
    const snapshotPath = path10.join(snapshotRoot, entry.name);
    const createdAtMs = snapshotCreatedAtMs(snapshotPath);
    if (nowMs - createdAtMs < graceMs) {
      result.pendingOrphanSnapshotDirs += 1;
      continue;
    }
    result.orphanSnapshotDirs += 1;
    candidates.push({ path: snapshotPath, kind: "snapshot-dir" });
  }
  for (const entry of undoEntries) {
    scanned += 1;
    pump(scanned);
    const match = /^history\.json\.tmp\.\d+\.(\d+)$/.exec(entry.name);
    if (!entry.isFile() || !match) {
      continue;
    }
    const tempPath = path10.join(undoDir, entry.name);
    const createdAtMs = Number(match[1]);
    if (nowMs - createdAtMs < graceMs) {
      result.pendingTempFiles += 1;
      continue;
    }
    result.staleTempFiles += 1;
    candidates.push({ path: tempPath, kind: "temp-file" });
  }
  pump(scanned, true);
  return { scan: result, candidates };
}
async function undoLast(ctx, eventId, dryRun = false) {
  return moveHistoryEntry(ctx, "undo", eventId, dryRun);
}
async function redoLast(ctx, eventId, dryRun = false) {
  return moveHistoryEntry(ctx, "redo", eventId, dryRun);
}
async function moveHistoryEntry(ctx, direction, eventId, dryRun = false) {
  if (!eventId) {
    throw new SodaError({ sdMessage: `soda: ${direction} requires an eventId positional argument.` });
  }
  if (dryRun) {
    const prepared = prepareHistoryMove(ctx, direction, eventId);
    return prepared.drift ? { ...prepared.op, wouldStashDrift: true } : prepared.op;
  }
  return withUndoWriterLeaseAsync(ctx.workspaceDir, async () => {
    const { history, from, to, op, target, drift } = prepareHistoryMove(ctx, direction, eventId);
    if (drift) {
      op.stash = writeUndoSnapshot(ctx, op.eventId, "current");
    }
    const restoreFrom = direction === "redo" && op.stash ? op.stash.file : target.file;
    const consumed = direction === "redo" ? op.stash : void 0;
    const worktreeOverlay = direction === "undo" && op.command === "submit" ? op.after.file : void 0;
    const worktreeScope = op.command === "revert" && !consumed ? op.worktreeExtra : void 0;
    await restoreUndoSnapshot(ctx, restoreFrom, worktreeOverlay, worktreeScope);
    if (consumed) {
      delete op.stash;
    }
    from.pop();
    if (direction === "redo") {
      const cleanupReason = enterUndoHistory(ctx, history, op);
      if (consumed) {
        fs.rmSync(consumed.file, { recursive: true, force: true });
      }
      return cleanupReason ? { ...op, cleanupReason, stash: consumed } : { ...op, stash: consumed };
    }
    to.push(op);
    writeUndoHistory(ctx.workspaceDir, history);
    return op;
  });
}
function prepareHistoryMove(ctx, direction, eventId) {
  const history = readUndoHistory(ctx.workspaceDir);
  const from = direction === "undo" ? history.undo : history.redo;
  const to = direction === "undo" ? history.redo : history.undo;
  const op = from.at(-1);
  if (!op) {
    throw new SodaError({ sdMessage: `soda: nothing to ${direction}.` });
  }
  if (op.eventId !== eventId) {
    throw new SodaError({
      sdMessage: `soda: event id ${JSON.stringify(eventId)} does not match the next ${direction}able event ${JSON.stringify(op.eventId)}.`
    });
  }
  const expected = direction === "undo" ? op.after : op.before;
  const target = direction === "undo" ? op.before : op.after;
  const currentHash = computeCurrentStateHash(ctx, op.worktreeExtra ?? [], op.command);
  return { history, from, to, op, target, drift: currentHash !== expected.stateHash };
}
function writeUndoSnapshot(ctx, eventId, label, extraWorktreeRels = [], command, options = {}) {
  const journalRoot = journalDir(ctx.workspaceDir);
  const file = path10.join(journalRoot, SNAPSHOT_PREFIX, `${eventId}-${label}`);
  fs.rmSync(file, { recursive: true, force: true });
  fs.mkdirSync(file, { recursive: true });
  const baseEntries = snapshotEntries(ctx, command, options);
  const entries = [
    ...baseEntries,
    ...extraWorktreeEntries(ctx, extraWorktreeRels, new Set(baseEntries.map((entry) => entry.name)))
  ];
  const head = readHeadDirect(ctx.repoRoot);
  const mainRepoRoot = path10.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = scopedSidequests(ctx.homeDir, mainRepoRoot);
  const captured = [];
  for (const entry of entries) {
    const dest = path10.join(file, ...entry.name.split("/"));
    fs.mkdirSync(path10.dirname(dest), { recursive: true });
    try {
      fs.copyFileSync(entry.sourcePath, dest, fs.constants.COPYFILE_FICLONE);
    } catch (err) {
      if (
        /* SAFETY: asserted as NodeJS.ErrnoException. */
        err.code === "ENOENT"
      ) {
        continue;
      }
      throw err;
    }
    captured.push(entry);
  }
  const stateInfo = snapshotStateInfo(ctx);
  const stateHash = hashEntries(
    captured.filter((entry) => !entry.restoreOnly).map((entry) => ({
      name: entry.name,
      sourcePath: path10.join(file, ...entry.name.split("/"))
    })),
    stateInfo
  );
  const manifest = {
    kind: "soda-undo-snapshot",
    version: SNAPSHOT_VERSION,
    createdAt: (/* @__PURE__ */ new Date()).toISOString(),
    repoRoot: mainRepoRoot,
    worktree: ctx.wtName,
    head: head.sha,
    ref: head.ref,
    stateHash,
    workspaceFiles: captured.filter((entry) => entry.name.startsWith(WORKSPACE_PREFIX)).length,
    worktreeFiles: captured.filter((entry) => entry.name.startsWith(WORKTREE_PREFIX)).length,
    sidequests: Object.keys(sidequests.sidequests).length
  };
  fs.writeFileSync(path10.join(file, MANIFEST), JSON.stringify(manifest, null, 2) + "\n", "utf8");
  fs.writeFileSync(path10.join(file, SIDEQUESTS), JSON.stringify(sidequests, null, 2) + "\n", "utf8");
  return {
    file,
    rel: path10.relative(journalRoot, file).split(path10.sep).join("/"),
    stateHash
  };
}
function computeCurrentStateHash(ctx, extraWorktreeRels = [], command) {
  const base = snapshotEntries(ctx, command);
  const extra = extraWorktreeEntries(ctx, extraWorktreeRels, new Set(base.map((entry) => entry.name)));
  return hashEntries([...base, ...extra], snapshotStateInfo(ctx), true);
}
function extraWorktreeEntries(ctx, extraRels, existingNames) {
  const out = [];
  for (const rel of extraRels) {
    const name = `${WORKTREE_PREFIX}${rel}`;
    if (existingNames.has(name)) {
      continue;
    }
    const sourcePath = path10.join(path10.dirname(ctx.workspaceDir), ...rel.split("/"));
    if (!fs.existsSync(sourcePath)) {
      continue;
    }
    existingNames.add(name);
    out.push({ name, sourcePath });
  }
  return out;
}
function createUndoWorktreeRecorder(ctx, eventId, command) {
  const seen = /* @__PURE__ */ new Set();
  const beforeWorktreeRoot = path10.join(
    journalDir(ctx.workspaceDir),
    SNAPSHOT_PREFIX,
    `${eventId}-before`,
    WORKTREE_PREFIX.slice(0, -1)
  );
  let beforeSettled = false;
  let beforeRewritten = false;
  let settleFailure;
  const settleBefore = () => {
    if (beforeSettled) {
      return;
    }
    beforeSettled = true;
    try {
      if (snapshotStateHashOnDisk(ctx, eventId) === computeCurrentStateHash(ctx, [], command)) {
        return;
      }
      beforeRewritten = true;
      writeUndoSnapshot(ctx, eventId, "before", [], command);
    } catch (err) {
      settleFailure = err instanceof Error ? err.message : String(err);
    }
  };
  return {
    record(repoRel) {
      settleBefore();
      const abs = path10.resolve(ctx.repoRoot, repoRel);
      const rel = path10.relative(path10.dirname(ctx.workspaceDir), abs).split(path10.sep).join("/");
      if (rel === "" || rel.startsWith("..") || path10.isAbsolute(rel) || seen.has(rel)) {
        return;
      }
      seen.add(rel);
      if (!fs.existsSync(abs)) {
        return;
      }
      const dest = path10.join(beforeWorktreeRoot, ...rel.split("/"));
      fs.mkdirSync(path10.dirname(dest), { recursive: true });
      fs.copyFileSync(abs, dest);
    },
    entries() {
      return [...seen];
    },
    settle() {
      settleBefore();
    },
    settled() {
      return beforeRewritten;
    },
    failure() {
      return settleFailure;
    }
  };
}
function snapshotStateHashOnDisk(ctx, eventId) {
  const manifestPath = path10.join(journalDir(ctx.workspaceDir), SNAPSHOT_PREFIX, `${eventId}-before`, MANIFEST);
  try {
    return (
      /* SAFETY: asserted as SnapshotManifest. */
      JSON.parse(fs.readFileSync(manifestPath, "utf8")).stateHash
    );
  } catch {
    return void 0;
  }
}
function rehashBeforeSnapshot(ctx, eventId, stateInfo) {
  const journalRoot = journalDir(ctx.workspaceDir);
  const file = path10.join(journalRoot, SNAPSHOT_PREFIX, `${eventId}-before`);
  const entries = [];
  for (const prefix of [WORKSPACE_PREFIX, WORKTREE_PREFIX]) {
    const root = path10.join(file, prefix.slice(0, -1));
    for (const rel of listSnapshotFiles(root)) {
      entries.push({ name: `${prefix}${rel}`, sourcePath: path10.join(root, ...rel.split("/")) });
    }
  }
  const stateHash = hashEntries(entries, stateInfo);
  const manifestPath = path10.join(file, MANIFEST);
  if (fs.existsSync(manifestPath)) {
    const manifest = (
      /* SAFETY: asserted as SnapshotManifest. */
      JSON.parse(fs.readFileSync(manifestPath, "utf8"))
    );
    manifest.stateHash = stateHash;
    manifest.worktreeFiles = entries.filter((entry) => entry.name.startsWith(WORKTREE_PREFIX)).length;
    fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", "utf8");
  }
  return {
    file,
    rel: path10.relative(journalRoot, file).split(path10.sep).join("/"),
    stateHash
  };
}
function snapshotEntries(ctx, command, options = {}) {
  const workspaceEntries = workspaceFiles(ctx.workspaceDir).flatMap((rel) => {
    const sourcePath = path10.join(ctx.workspaceDir, rel);
    if (isExcludedRegisteredTempResidue(sourcePath, ctx)) {
      return [];
    }
    return [{
      name: `${WORKSPACE_PREFIX}${rel}`,
      sourcePath
    }];
  });
  if (capturesDurableWorkspaceOnly(command)) {
    if (!options.restoreOnlyWorktreePayload) {
      return workspaceEntries;
    }
    const pendingEntries = pendingWorktreeFiles(ctx.workspaceDir, ctx.wtName);
    const pendingNames = new Set(pendingEntries.map((entry) => entry.name));
    for (const rel of options.restoreOnlyWorktreeRels ?? []) {
      const name = `${WORKTREE_PREFIX}${rel}`;
      if (pendingNames.has(name)) {
        continue;
      }
      const sourcePath = path10.join(path10.dirname(ctx.workspaceDir), ...rel.split("/"));
      if (fs.existsSync(sourcePath)) {
        pendingEntries.push({ name, sourcePath });
        pendingNames.add(name);
      }
    }
    return [
      ...workspaceEntries,
      ...pendingEntries.map((entry) => ({ ...entry, restoreOnly: true }))
    ];
  }
  return [...workspaceEntries, ...pendingWorktreeFiles(ctx.workspaceDir, ctx.wtName)];
}
function isExcludedRegisteredTempResidue(sourcePath, ctx) {
  const descriptor = findPersistentStoreDescriptorForPath(sourcePath, {
    repoRoot: ctx.repoRoot,
    workspaceDir: ctx.workspaceDir,
    wtName: ctx.wtName,
    homeDir: ctx.homeDir
  });
  if (!descriptor) {
    return false;
  }
  return descriptor.classification === "ephemeral" && descriptor.doctorAction !== "none" && descriptor.matchMode === "custom";
}
function entryHashBytes(entry, data) {
  if (!entry.name.startsWith(WORKSPACE_PREFIX) || !entry.name.endsWith(".json")) {
    return data;
  }
  try {
    return Buffer.from(stableStringify(normalizeStateValue(JSON.parse(data.toString("utf8")))), "utf8");
  } catch {
    return data;
  }
}
function hashEntries(entries, stateInfo, skipMissing = false) {
  const hash = crypto2.createHash("sha256");
  for (const entry of [...entries].sort((a, b) => a.name.localeCompare(b.name))) {
    let data;
    try {
      data = fs.readFileSync(entry.sourcePath);
    } catch (err) {
      if (skipMissing && /* SAFETY: asserted as NodeJS.ErrnoException. */
      err.code === "ENOENT") {
        continue;
      }
      throw err;
    }
    hash.update(entry.name, "utf8");
    hash.update("\0");
    hash.update(entryHashBytes(entry, data));
    hash.update("\0");
  }
  if (stateInfo !== void 0) {
    hash.update("state", "utf8");
    hash.update("\0");
    hash.update(stateInfo, "utf8");
    hash.update("\0");
  }
  return hash.digest("hex");
}
function semanticFingerprint(ctx, command) {
  const hash = crypto2.createHash("sha256");
  for (const entry of snapshotEntries(ctx, command).sort((a, b) => a.name.localeCompare(b.name))) {
    hash.update(entry.name, "utf8");
    hash.update("\0");
    if (entry.name === `${WORKSPACE_PREFIX}streams.json`) {
      const streams = (
        /* SAFETY: asserted as unknown. */
        JSON.parse(fs.readFileSync(entry.sourcePath, "utf8"))
      );
      hash.update(stableStringify(normalizeStateValue(streams)), "utf8");
    } else {
      hash.update(fs.readFileSync(entry.sourcePath));
    }
    hash.update("\0");
  }
  hash.update("state", "utf8");
  hash.update("\0");
  hash.update(snapshotStateInfo(ctx), "utf8");
  hash.update("\0");
  return hash.digest("hex");
}
function snapshotStateInfo(ctx) {
  const head = readHeadDirect(ctx.repoRoot);
  const streams = normalizeStateValue(safeReadStreams(ctx.workspaceDir));
  return stableStringify({
    worktree: ctx.wtName,
    head: head.sha ?? null,
    ref: head.ref ?? null,
    streams
  });
}
function normalizeStateValue(value) {
  if (Array.isArray(value)) {
    return value.map((entry) => normalizeStateValue(entry));
  }
  if (!value || !isObjectOrNull(value)) {
    return (
      /* SAFETY: asserted as JsonValue. */
      value
    );
  }
  const out = {};
  for (const [key, entry] of Object.entries(
    /* SAFETY: asserted as JsonObject. */
    value
  )) {
    if (key === "createdAt" || key === "updatedAt") {
      continue;
    }
    out[key] = normalizeStateValue(entry);
  }
  return out;
}
function stableStringify(value) {
  if (Array.isArray(value)) {
    return `[${value.map((entry) => stableStringify(entry)).join(",")}]`;
  }
  if (value && isObjectOrNull(value)) {
    const entries = Object.entries(
      /* SAFETY: asserted as JsonObject. */
      value
    ).sort(([a], [b]) => a.localeCompare(b));
    return `{${entries.map(([key, entry]) => `${JSON.stringify(key)}:${stableStringify(entry)}`).join(",")}}`;
  }
  return JSON.stringify(value);
}
function snapshotCreatedAtMs(snapshotPath) {
  const manifestPath = path10.join(snapshotPath, MANIFEST);
  if (fs.existsSync(manifestPath)) {
    try {
      const manifest = (
        /* SAFETY: asserted as AssertionContract. */
        JSON.parse(fs.readFileSync(manifestPath, "utf8"))
      );
      const createdAtMs = isRuntimeString(manifest.createdAt) ? Date.parse(manifest.createdAt) : Number.NaN;
      if (Number.isFinite(createdAtMs)) {
        return createdAtMs;
      }
    } catch {
    }
  }
  return fs.statSync(snapshotPath).mtimeMs;
}
function removeTreeAndCount(root) {
  let bytes = 0;
  const stack = [{ path: root, phase: "walk" }];
  while (stack.length > 0) {
    const item = stack.pop();
    if (item.phase === "rmdir") {
      try {
        fs.rmdirSync(item.path);
      } catch {
      }
      continue;
    }
    let names;
    try {
      names = fs.readdirSync(item.path);
    } catch {
      continue;
    }
    stack.push({ path: item.path, phase: "rmdir" });
    for (const name of names) {
      const absolute = path10.join(item.path, name);
      try {
        const stat = fs.lstatSync(absolute);
        if (stat.isSymbolicLink()) {
          fs.unlinkSync(absolute);
          continue;
        }
        if (stat.isDirectory()) {
          stack.push({ path: absolute, phase: "walk" });
        } else {
          if (stat.isFile()) {
            bytes += stat.size;
          }
          fs.unlinkSync(absolute);
        }
      } catch {
      }
    }
  }
  return bytes;
}
function fileByteSize(target) {
  try {
    return fs.lstatSync(target).size;
  } catch {
    return 0;
  }
}
var UNDO_PROGRESS_INTERVAL_MS = 80;
function makeUndoProgress(onProgress, phase, total) {
  if (!onProgress) {
    return () => {
    };
  }
  let lastEmitMs = 0;
  return (current, final = false) => {
    const nowMs = Date.now();
    if (!final && nowMs - lastEmitMs < UNDO_PROGRESS_INTERVAL_MS) {
      return;
    }
    lastEmitMs = nowMs;
    onProgress({ phase, current, total });
  };
}
async function restoreUndoSnapshot(ctx, file, worktreeOverlay, worktreeScope) {
  const manifestPath = path10.join(file, MANIFEST);
  if (!fs.existsSync(manifestPath)) {
    throw new SodaError({ sdMessage: "soda: undo snapshot is missing manifest.json." });
  }
  const manifest = (
    /* SAFETY: asserted as SnapshotManifest. */
    JSON.parse(fs.readFileSync(manifestPath, "utf8"))
  );
  if (manifest.kind !== "soda-undo-snapshot" || manifest.version !== SNAPSHOT_VERSION) {
    throw new SodaError({ sdMessage: "soda: undo snapshot format is not supported." });
  }
  const currentStreams = safeReadStreams(ctx.workspaceDir);
  const currentHead = readHeadDirect(ctx.repoRoot).sha;
  replaceWorkspaceFiles(ctx.workspaceDir, file);
  const restoredStreams = safeReadStreams(ctx.workspaceDir);
  restoreStreamRefs(ctx.repoRoot, currentStreams, restoredStreams);
  if (worktreeScope && worktreeScope.length > 0 && currentHead === manifest.head) {
    restoreScopedWorktreeFiles(ctx, file, worktreeScope, worktreeOverlay);
  } else {
    restoreHead(ctx.repoRoot, manifest);
    restoreWorktreeFiles(ctx, file, worktreeOverlay);
  }
  restoreDeletedPendingFiles(ctx);
  await restoreSidequests(ctx, file);
}
function replaceWorkspaceFiles(workspaceDir, snapshotDir) {
  if (fs.existsSync(workspaceDir)) {
    for (const entry of fs.readdirSync(workspaceDir, { withFileTypes: true })) {
      if (NON_UNDOABLE_WORKSPACE_ENTRIES.has(entry.name)) {
        continue;
      }
      fs.rmSync(path10.join(workspaceDir, entry.name), { recursive: true, force: true });
    }
  }
  const sourceRoot = path10.join(snapshotDir, "workspace");
  for (const rel of listSnapshotFiles(sourceRoot)) {
    assertSafeArchivePath(rel);
    const dest = path10.join(workspaceDir, rel);
    fs.mkdirSync(path10.dirname(dest), { recursive: true });
    fs.copyFileSync(path10.join(sourceRoot, ...rel.split("/")), dest);
  }
}
function restoreWorktreeFiles(ctx, snapshotDir, worktreeOverlay) {
  if (ctx.repoRoot && fs.existsSync(path10.join(ctx.repoRoot, ".git"))) {
    const head = readHeadDirect(ctx.repoRoot).sha;
    if (head) {
      const reset = pal.worktree.resetHard(head, ctx.repoRoot);
      if (reset.status !== 0) {
        throw new SodaError({ sdMessage: `soda: failed to reset worktree during undo: ${reset.stderr.trim()}` });
      }
    }
  }
  for (const sourceRoot of [
    path10.join(snapshotDir, "worktree"),
    ...worktreeOverlay ? [path10.join(worktreeOverlay, "worktree")] : []
  ]) {
    for (const rel of listSnapshotFiles(sourceRoot)) {
      assertSafeArchivePath(rel);
      const dest = path10.join(ctx.repoRoot, rel);
      fs.mkdirSync(path10.dirname(dest), { recursive: true });
      fs.copyFileSync(path10.join(sourceRoot, ...rel.split("/")), dest);
    }
  }
}
function restoreScopedWorktreeFiles(ctx, snapshotDir, worktreeScope, worktreeOverlay) {
  const sourceRoots = [
    path10.join(snapshotDir, "worktree"),
    ...worktreeOverlay ? [path10.join(worktreeOverlay, "worktree")] : []
  ];
  for (const rel of worktreeScope) {
    assertSafeArchivePath(rel);
    const dest = path10.join(ctx.repoRoot, ...rel.split("/"));
    let restored = false;
    for (const sourceRoot of sourceRoots) {
      const source = path10.join(sourceRoot, ...rel.split("/"));
      if (!fs.existsSync(source)) {
        continue;
      }
      fs.mkdirSync(path10.dirname(dest), { recursive: true });
      fs.copyFileSync(source, dest);
      restored = true;
    }
    if (!restored) {
      fs.rmSync(dest, { force: true });
    }
  }
}
function restoreDeletedPendingFiles(ctx) {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      if (file.action === "delete") {
        fs.rmSync(file.workspacePath, { force: true });
      }
    }
  }
}
function restoreHead(repoRoot, manifest) {
  if (!manifest.head) {
    return;
  }
  if (manifest.ref?.startsWith("refs/heads/")) {
    const update = pal.refs.updateRef(manifest.ref, manifest.head, repoRoot);
    if (update.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to restore ${manifest.ref}: ${update.stderr.trim()}` });
    }
    const branch = manifest.ref.replace(/^refs\/heads\//, "");
    const checkout2 = pal.worktree.checkout(branch, repoRoot);
    if (checkout2.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to checkout ${branch}: ${checkout2.stderr.trim()}` });
    }
    return;
  }
  const checkout = pal.worktree.checkoutDetach(manifest.head, repoRoot);
  if (checkout.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to checkout ${manifest.head}: ${checkout.stderr.trim()}` });
  }
}
function restoreStreamRefs(repoRoot, before, after) {
  for (const name of Object.keys(before.streams)) {
    if (name !== "default" && !after.streams[name]) {
      pal.refs.deleteRef(`refs/sd/streams/${name}`, repoRoot);
    }
  }
  for (const [name, stream] of Object.entries(after.streams)) {
    if (name === "default" || !stream.tip) {
      continue;
    }
    const update = pal.refs.updateRef(`refs/sd/streams/${name}`, stream.tip, repoRoot);
    if (update.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to restore stream ${name}: ${update.stderr.trim()}` });
    }
  }
}
async function restoreSidequests(ctx, snapshotDir) {
  const sidequests = path10.join(snapshotDir, SIDEQUESTS);
  if (!fs.existsSync(sidequests)) {
    return;
  }
  const mainRepoRoot = path10.dirname(mainGitDir(ctx.repoRoot));
  const parsed = (
    /* SAFETY: asserted as ReturnType<typeof readGlobalSidequests>. */
    JSON.parse(fs.readFileSync(sidequests, "utf8"))
  );
  await mutateGlobalSidequests(ctx.homeDir, (registry) => {
    for (const [name, entry] of Object.entries(registry.sidequests)) {
      if (path10.resolve(entry.repoRoot) === path10.resolve(mainRepoRoot)) {
        delete registry.sidequests[name];
      }
    }
    for (const [name, entry] of Object.entries(parsed.sidequests ?? {})) {
      registry.sidequests[name] = { ...entry, repoRoot: mainRepoRoot };
    }
  });
}
function safeReadStreams(workspaceDir) {
  try {
    return readStreams(workspaceDir);
  } catch {
    return { schemaVersion: 4, streams: { default: { name: "default", createdAt: (/* @__PURE__ */ new Date(0)).toISOString() } }, current: {} };
  }
}
function pendingWorktreeFiles(workspaceDir, wtName) {
  const pending = readPending(workspaceDir, wtName);
  const workspaceRoot = path10.dirname(workspaceDir);
  return pendingWorktreeRels(pending, workspaceRoot, workspaceDir).map((rel) => ({
    name: `${WORKTREE_PREFIX}${rel}`,
    sourcePath: path10.join(workspaceRoot, ...rel.split("/"))
  }));
}
function pendingWorktreeRelsFromSnapshot(ctx, snapshotFile) {
  const snapshotWorkspaceDir = path10.join(snapshotFile, WORKSPACE_PREFIX.slice(0, -1));
  const pending = readPending(snapshotWorkspaceDir, ctx.wtName);
  return pendingWorktreeRels(pending, path10.dirname(ctx.workspaceDir), repoWorkspaceDir(ctx.repoRoot));
}
function pendingWorktreeRels(pending, workspaceRoot, excludedRoot) {
  const rels = [];
  const resolvedExcludedRoot = excludedRoot ? path10.resolve(excludedRoot) : void 0;
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      const resolvedWorkspacePath = path10.resolve(file.workspacePath);
      if (file.action === "delete" || !fs.existsSync(resolvedWorkspacePath)) {
        continue;
      }
      if (resolvedExcludedRoot) {
        const excludedRel = path10.relative(resolvedExcludedRoot, resolvedWorkspacePath);
        if (excludedRel === "" || !excludedRel.startsWith("..") && !path10.isAbsolute(excludedRel)) {
          continue;
        }
      }
      const rel = path10.relative(workspaceRoot, resolvedWorkspacePath).split(path10.sep).join("/");
      if (rel.startsWith("..") || path10.isAbsolute(rel)) {
        continue;
      }
      rels.push(rel);
    }
  }
  return rels;
}
function workspaceFiles(workspaceDir) {
  const out = [];
  const walk = (dir, prefix) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === "journal" || entry.name === "carry-guard" || entry.name === "git-hooks" || entry.name === "vdiff") {
        continue;
      }
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const abs = path10.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(abs, rel);
      } else if (entry.isFile()) {
        if (NON_UNDOABLE_WORKSPACE_ENTRIES.has(entry.name) || rel.split("/").includes("carry-guard")) {
          continue;
        }
        out.push(rel);
      }
    }
  };
  if (fs.existsSync(workspaceDir)) {
    walk(workspaceDir, "");
  }
  return out.sort();
}
function scopedSidequests(homeDir, repoRoot) {
  const registry = readGlobalSidequests(homeDir);
  const sidequests = Object.fromEntries(
    Object.entries(registry.sidequests).filter(([, entry]) => path10.resolve(entry.repoRoot) === path10.resolve(repoRoot))
  );
  return { version: registry.version, sidequests };
}
function evictUndoHistory(workspaceDir, history, retention) {
  const countKeepFrom = Math.max(0, history.undo.length - retention.maxEntries);
  const floorKeepFrom = Math.max(0, history.undo.length - retention.minEntries);
  let byteKeepFrom = 0;
  let bytes = 0;
  const budget = { files: 1e5 };
  for (let index = history.undo.length - 1; index >= 0; index -= 1) {
    const measured = measureOperationSnapshotBytes(workspaceDir, history.undo[index], retention.maxBytes - bytes, budget);
    if (measured.exceeded) {
      byteKeepFrom = Math.max(index + 1, floorKeepFrom);
      break;
    }
    bytes += measured.bytes;
  }
  const evictCount = Math.min(
    Math.max(countKeepFrom, byteKeepFrom),
    Math.max(0, history.undo.length - retention.minEntries)
  );
  return history.undo.splice(0, evictCount);
}
function measureOperationSnapshotBytes(workspaceDir, operation, remainingBytes, budget) {
  if (remainingBytes < 0) {
    return { bytes: 0, exceeded: true };
  }
  let bytes = 0;
  const snapshotRoot = path10.join(journalDir(workspaceDir), SNAPSHOT_PREFIX);
  const stack = [
    path10.join(snapshotRoot, `${operation.eventId}-before`),
    path10.join(snapshotRoot, `${operation.eventId}-after`),
    path10.join(snapshotRoot, `${operation.eventId}-current`)
  ];
  while (stack.length > 0) {
    const current = stack.pop();
    if (!fs.existsSync(current)) {
      continue;
    }
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const entryPath = path10.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(entryPath);
      } else if (entry.isFile()) {
        budget.files -= 1;
        if (budget.files < 0) {
          return { bytes, exceeded: true };
        }
        bytes += fs.statSync(entryPath).size;
        if (bytes > remainingBytes) {
          return { bytes, exceeded: true };
        }
      }
    }
  }
  return { bytes, exceeded: false };
}
function discardRedoRetainingStashes(ctx, history, retention) {
  const discardedAt = (/* @__PURE__ */ new Date()).toISOString();
  const retained = history.stashes ?? [];
  for (const operation of history.redo) {
    if (operation.stash) {
      retained.push({
        eventId: operation.eventId,
        command: operation.command,
        recordedAt: operation.recordedAt,
        discardedAt,
        stash: operation.stash
      });
      continue;
    }
    cleanupEventSnapshots(ctx, operation.eventId);
  }
  history.redo = [];
  const evicted = retained.splice(0, Math.max(0, retained.length - retention.maxEntries));
  for (const entry of evicted) {
    try {
      fs.rmSync(path10.join(journalDir(ctx.workspaceDir), entry.stash.rel), { recursive: true, force: true });
    } catch {
    }
  }
  history.stashes = retained.length > 0 ? retained : void 0;
}
function enterUndoHistory(ctx, history, operation, retention = resolveUndoRetention(ctx)) {
  history.undo.push(operation);
  const evicted = evictUndoHistory(ctx.workspaceDir, history, retention);
  writeUndoHistory(ctx.workspaceDir, history);
  let cleanupReason;
  for (const removed of evicted) {
    try {
      cleanupEventSnapshots(ctx, removed.eventId);
    } catch (err) {
      cleanupReason ??= `undo retention left reclaimable snapshots: ${err instanceof Error ? err.message : String(err)}`;
    }
  }
  return cleanupReason;
}
function resolveUndoRetention(ctx) {
  const resolver = new ConfigResolver({
    repoRoot: ctx.repoRoot,
    workspaceDir: ctx.workspaceDir,
    homeDir: ctx.homeDir
  });
  return undoRetentionFromConfig((key) => resolver.resolve(key)?.value);
}
function writeUndoHistory(workspaceDir, history) {
  const p = undoHistoryPath(workspaceDir);
  atomicWriteFileSync(p, JSON.stringify(history, null, 2) + "\n");
}
function emptyHistory() {
  return { version: INDEX_VERSION, undo: [], redo: [] };
}
function assertSafeArchivePath(rel) {
  if (rel === "" || rel.includes("\0") || path10.isAbsolute(rel) || rel.split("/").includes("..")) {
    throw new SodaError({ sdMessage: `soda: unsafe undo archive path ${JSON.stringify(rel)}.` });
  }
}
function listSnapshotFiles(root) {
  const out = [];
  const walk = (dir, prefix) => {
    if (!fs.existsSync(dir)) {
      return;
    }
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const abs = path10.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(abs, rel);
      } else if (entry.isFile()) {
        out.push(rel);
      }
    }
  };
  walk(root, "");
  return out.sort();
}

// src/runtime.ts
import path11 from "node:path";

// src/journal/eventId.ts
function newJournalEventId() {
  return crypto.randomUUID();
}

// src/journal/types.ts
var JOURNAL_SCHEMA_VERSION = 1;

// src/journal/captureContract.ts
var JOURNAL_CAPTURE_EXEMPT = /* @__PURE__ */ new Map([
  ["status", "deliberately ultra-light shell-prompt snapshot; bypasses buildContext for latency"],
  ["update", "self-update (git pull + npm install + rebuild); not a workspace operation"],
  ["schema", "emits the static command catalog; does no repo work"],
  ["doctor", "recovery health check and repair; fix mode must not snapshot broken state before removing it"],
  ["opened", "read-only pending-changelist view; reports auto-discovery as an overlay without writing workspace state"],
  ["diff", "read-only diff rendering; reports auto-discovery as an overlay without writing workspace state"],
  ["review", "read-only agent control plane over durable review sessions; never mutates workspace state"],
  ["help", "usage text handled by commander"],
  ["journal", "reads the recorder; must not record itself (avoids self-noise and recursion)"],
  ["uninit", "tears down the workspace and its journal; cannot record a begin/end into state it is deleting"],
  ["dev", "developer-only git interlock toggle that writes plain text directly and never touches workspace state"]
]);
function isJournalCaptureExempt(command) {
  return JOURNAL_CAPTURE_EXEMPT.has(command);
}

// src/runtime.ts
var ESTABLISHING_VERBS = /* @__PURE__ */ new Set(["init", "clone", "connect"]);
function assertInitialized(globals) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return;
  }
  if (!isWorkspaceInitialized(repoRoot)) {
    throw notInitialized(repoRoot);
  }
}
async function runCommand(name, globals, fn, contextOpts = {}) {
  return runCommandWithContextMode(name, globals, true, fn, contextOpts, "command");
}
async function runLiveReadCommand(name, globals, fn) {
  return runCommandWithContextMode(name, globals, true, fn, {}, "context");
}
async function runReadCommand(name, globals, fn) {
  return runCommandWithContextMode(name, globals, false, fn);
}
async function runTextReadCommand(name, globals, fn) {
  const io = globals.host ?? productionHost;
  try {
    assertInitialized(globals);
  } catch (err) {
    return handleError(name, err, null, io);
  }
  const capture = beginJournalCapture(name, globals);
  globals.journalEventId = capture?.eventId;
  maybeWarnUndoCaptureGap(capture, io, name, capture?.undo);
  let ctx;
  let finishBuildContext;
  try {
    finishBuildContext = startPerfSpan(globals.perf, "runtime:build-context");
    ctx = await buildContext({ cwd: process.cwd(), globals, mutate: false });
  } catch (err) {
    finishBuildContext?.();
    return handleError(name, err, capture, io);
  }
  finishBuildContext?.();
  if (ctx.reconcileReport.message) {
    io.err(`${ctx.reconcileReport.message}
`);
  }
  let finishCommand;
  try {
    finishCommand = startPerfSpan(globals.perf, "runtime:command");
    const text = await fn(ctx);
    if (text !== void 0) {
      io.out(text);
    }
    writeJournalEnd(capture, {
      status: "ok",
      exitCode: 0,
      outputPreview: text ?? "",
      lifecycleHooks: globals.lifecycleHooks?.length ? globals.lifecycleHooks : void 0
    }, io);
  } catch (err) {
    finishCommand?.();
    return handleError(name, err, capture, io);
  }
  finishCommand?.();
}
async function runDiagnosticCommand(name, globals, fn, contextOpts = {}, unsubmitGuardScope = "none") {
  return runCommandWithContextMode(
    name,
    globals,
    false,
    fn,
    { refreshStaleCheckout: false, ...contextOpts },
    unsubmitGuardScope
  );
}
function startPerfSpan(perf, name) {
  if (!perf) {
    return void 0;
  }
  perf.startSpan(name);
  return () => perf.endSpan(name);
}
async function runCommandWithContextMode(name, globals, mutateContext, fn, contextOpts = {}, unsubmitGuardScope = "none") {
  if (unsubmitGuardScope === "command") {
    const workspaceDir = initializedWorkspaceDir(globals);
    if (workspaceDir) {
      return withUnsubmitGuard(workspaceDir, () => runCommandWithContextMode(name, globals, mutateContext, fn, contextOpts, "none"));
    }
  }
  const io = globals.host ?? productionHost;
  try {
    assertInitialized(globals);
  } catch (err) {
    return handleError(name, err, null, io);
  }
  ensureDisabledGitHooksEmpty();
  const capture = beginJournalCapture(name, globals);
  globals.journalEventId = capture?.eventId;
  const undoCaptureGap = buildUndoCaptureGapMeta(capture, name);
  maybeWarnUndoCaptureGap(capture, io, name, capture?.undo);
  let ctx;
  let finishBuildContext;
  try {
    finishBuildContext = startPerfSpan(globals.perf, "runtime:build-context");
    const build = () => buildContext({ cwd: process.cwd(), globals, mutate: mutateContext, ...contextOpts });
    const workspaceDir = unsubmitGuardScope === "context" ? initializedWorkspaceDir(globals) : null;
    ctx = workspaceDir ? await withUnsubmitGuard(workspaceDir, build) : await build();
  } catch (err) {
    finishBuildContext?.();
    return handleError(name, err, capture, io);
  }
  function initializedWorkspaceDir(globals2) {
    try {
      const repoRoot = findRepoRoot(globals2.workingDir ?? process.cwd());
      return isWorkspaceInitialized(repoRoot) ? repoWorkspaceDir(repoRoot) : null;
    } catch {
      return null;
    }
  }
  finishBuildContext?.();
  if (ctx.reconcileReport.message) {
    io.err(`${ctx.reconcileReport.message}
`);
  }
  let finishCommand;
  try {
    finishCommand = startPerfSpan(globals.perf, "runtime:command");
    const rs = await fn(ctx);
    const out = await emitResult(rs, io, undoCaptureGap);
    writeJournalEnd(capture, {
      status: "ok",
      exitCode: 0,
      outputPreview: out,
      lifecycleHooks: globals.lifecycleHooks?.length ? globals.lifecycleHooks : void 0
    }, io);
  } catch (err) {
    finishCommand?.();
    return handleError(name, err, capture, io);
  }
  finishCommand?.();
}
async function runMutatingCommand(name, globals, action, fn) {
  return runCommand(
    name,
    globals,
    (ctx) => guardedMutation(ctx.workspaceDir, ctx.wtName, action, () => fn(ctx))
  );
}
async function runGlobalCommand(name, globals, fn, guardRepoRoots = () => []) {
  const preflightContext = buildGlobalContext({ cwd: process.cwd(), globals });
  const repoRoots = [
    ...preflightContext.repoRoot ? [preflightContext.repoRoot] : [],
    ...guardRepoRoots(preflightContext)
  ];
  const workspaceDirs = initializedWorkspaceDirs(repoRoots);
  return withRepositoryUnsubmitGuards(repoRoots, () => runGlobalCommandUnlocked(name, globals, fn, workspaceDirs));
}
function withRepositoryUnsubmitGuards(repoRoots, fn) {
  const guarded = initializedWorkspaceDirs(repoRoots);
  const acquire2 = (index) => {
    const workspaceDir = guarded[index];
    if (!workspaceDir) {
      return fn();
    }
    return withUnsubmitGuard(workspaceDir, () => acquire2(index + 1));
  };
  return acquire2(0);
}
function initializedWorkspaceDirs(repoRoots) {
  return [...new Set(repoRoots.flatMap((repoRoot) => {
    try {
      return isWorkspaceInitialized(repoRoot) ? [repoWorkspaceDir(repoRoot)] : [];
    } catch {
      return [];
    }
  }))].sort((a, b) => a.localeCompare(b));
}
async function runGlobalCommandUnlocked(name, globals, fn, guardedWorkspaceDirs) {
  const io = globals.host ?? productionHost;
  if (!ESTABLISHING_VERBS.has(name)) {
    try {
      assertInitialized(globals);
    } catch (err) {
      return handleError(name, err, null, io);
    }
  }
  const capture = beginJournalCapture(name, globals);
  globals.journalEventId = capture?.eventId;
  const undoCaptureGap = buildUndoCaptureGapMeta(capture, name);
  maybeWarnUndoCaptureGap(capture, io, name, capture?.undo);
  try {
    const ctx = buildGlobalContext({ cwd: process.cwd(), globals });
    for (const workspaceDir of guardedWorkspaceDirs) {
      assertUnsubmitRecoveryAccess(workspaceDir, "", void 0);
    }
    const rs = await fn(ctx);
    const out = await emitResult(rs, io, undoCaptureGap);
    writeJournalEnd(capture, { status: "ok", exitCode: 0, outputPreview: out }, io);
  } catch (err) {
    return handleError(name, err, capture, io);
  }
}
function maybeWriteJournalSentinel(command, globals, io) {
  if (!command || globals.journalEventId || isJournalCaptureExempt(command)) {
    return;
  }
  const sentinelEventId = newJournalEventId();
  const record = {
    v: JOURNAL_SCHEMA_VERSION,
    type: "sentinel",
    ts: (/* @__PURE__ */ new Date()).toISOString(),
    command,
    argv: process.argv.slice(2),
    cwd: globals.workingDir ?? process.cwd(),
    pid: process.pid,
    eventId: sentinelEventId,
    reason: "missing journal begin"
  };
  appendRecord(resolveJournalSinkDir(globals), record);
  io?.err(`soda: warning: missing journal begin/sentinel forensics for command=${command} event evidence=${sentinelEventId}
`);
}
function resolveJournalSinkDir(globals) {
  const homeDir = (globals.host ?? productionHost).homeDir();
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    const workspaceDir = repoWorkspaceDir(repoRoot);
    if (!fs.existsSync(workspaceDir)) {
      return profileJournalDir(homeDir);
    }
    ensureSdExcluded(repoRoot);
    return journalDir(workspaceDir);
  } catch {
    return profileJournalDir(homeDir);
  }
}
function beginJournalCapture(name, globals, opts = {}) {
  if (!opts.force && isJournalCaptureExempt(name)) {
    return null;
  }
  const startedAtMs = Date.now();
  try {
    let dir;
    let worktree = null;
    let repoRoot = null;
    try {
      repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    } catch {
      repoRoot = null;
    }
    if (repoRoot && fs.existsSync(repoWorkspaceDir(repoRoot))) {
      const workspaceDir = repoWorkspaceDir(repoRoot);
      ensureSdExcluded(repoRoot);
      dir = journalDir(workspaceDir);
      try {
        worktree = worktreeName(repoRoot);
      } catch {
        worktree = null;
      }
      const recovery = readRecoveryMeta(repoRoot, workspaceDir, worktree);
      const eventId2 = newJournalEventId();
      const homeDir2 = (globals.host ?? productionHost).homeDir();
      const undo2 = repoRoot && workspaceDir && worktree && homeDir2 ? beginUndoCapture(
        { repoRoot, workspaceDir, wtName: worktree, homeDir: homeDir2 },
        name,
        process.argv.slice(2),
        eventId2
      ) : { eligible: false, reason: "no worktree context" };
      const undoWorktreeRecorder = worktree && undo2.eligible ? createUndoWorktreeRecorder({ repoRoot, workspaceDir, wtName: worktree, homeDir: homeDir2 }, eventId2, name) : void 0;
      globals.undoWorktreeRecorder = undoWorktreeRecorder;
      const begin2 = {
        v: JOURNAL_SCHEMA_VERSION,
        type: "begin",
        eventId: eventId2,
        ts: (/* @__PURE__ */ new Date()).toISOString(),
        command: name,
        argv: process.argv.slice(2),
        cwd: globals.workingDir ?? process.cwd(),
        worktree,
        pid: process.pid,
        recovery,
        undo: toUndoRecordMeta(undo2, name, eventId2)
      };
      appendRecord(dir, begin2);
      return {
        dir,
        eventId: eventId2,
        startedAtMs,
        command: name,
        argv: process.argv.slice(2),
        worktree,
        repoRoot,
        workspaceDir,
        homeDir: homeDir2,
        recovery,
        undo: undo2,
        undoWorktreeRecorder
      };
    } else {
      dir = profileJournalDir((globals.host ?? productionHost).homeDir());
    }
    const eventId = newJournalEventId();
    const homeDir = (globals.host ?? productionHost).homeDir();
    const undo = { eligible: false, reason: "no worktree context" };
    const begin = {
      v: JOURNAL_SCHEMA_VERSION,
      type: "begin",
      eventId,
      ts: (/* @__PURE__ */ new Date()).toISOString(),
      command: name,
      argv: process.argv.slice(2),
      cwd: globals.workingDir ?? process.cwd(),
      worktree,
      pid: process.pid,
      undo: toUndoRecordMeta(undo, name, eventId)
    };
    appendRecord(dir, begin);
    return {
      dir,
      eventId,
      startedAtMs,
      command: name,
      argv: process.argv.slice(2),
      worktree,
      homeDir,
      undo
    };
  } catch {
    return null;
  }
}
var beginBlackboxCapture = beginJournalCapture;
async function emitResult(rs, io, meta) {
  let preview = "";
  for (const fragment of resultOrStructuredFragments(rs, meta ? { undoCaptureGap: meta } : void 0)) {
    if (preview.length < OUTPUT_PREVIEW_CAP_BYTES) {
      preview += fragment;
    }
    io.out(fragment);
    const saturated = io.outBackpressure?.();
    if (saturated) {
      await saturated;
    }
  }
  return preview;
}
function writeJournalEnd(capture, end, io) {
  if (capture === null) {
    return;
  }
  try {
    const outcome = finishUndo(capture, end.status);
    const recovery = readEndRecovery(capture);
    maybeWarnUndoCaptureGap(capture, io, capture.command, outcome ?? capture.undo);
    appendRecord(capture.dir, {
      v: JOURNAL_SCHEMA_VERSION,
      type: "end",
      eventId: capture.eventId,
      ts: (/* @__PURE__ */ new Date()).toISOString(),
      status: end.status,
      exitCode: end.exitCode,
      durationMs: Date.now() - capture.startedAtMs,
      errorMessage: end.errorMessage,
      error: end.error,
      outputPreview: end.outputPreview,
      lifecycleHooks: end.lifecycleHooks,
      recovery,
      undo: toUndoRecordMeta(outcome ?? capture.undo, capture.command, capture.eventId)
    });
  } catch {
  }
  function finishUndo(capture2, status) {
    if (!capture2.repoRoot || !capture2.workspaceDir || !capture2.worktree) {
      return void 0;
    }
    return finishUndoCapture(
      { repoRoot: capture2.repoRoot, workspaceDir: capture2.workspaceDir, wtName: capture2.worktree, homeDir: capture2.homeDir },
      capture2.eventId,
      capture2.command,
      capture2.argv,
      capture2.worktree,
      status,
      capture2.undo,
      capture2.undoWorktreeRecorder?.entries() ?? [],
      {
        rewritten: capture2.undoWorktreeRecorder?.settled() ?? false,
        failure: capture2.undoWorktreeRecorder?.failure()
      }
    );
  }
}
function readEndRecovery(capture) {
  if (capture.repoRoot && capture.workspaceDir) {
    return readRecoveryMeta(capture.repoRoot, capture.workspaceDir, capture.worktree);
  }
  return capture.recovery;
}
var writeBlackboxEnd = writeJournalEnd;
function toUndoRecordMeta(undo, command, eventId) {
  if (!undo) {
    return void 0;
  }
  const snapshot = undo.snapshot ?? undo.before;
  if (undo.eligible) {
    return {
      eligible: true,
      reason: undo.reason,
      snapshot: snapshot?.rel,
      stateHash: snapshot?.stateHash,
      command,
      eventId
    };
  }
  return {
    eligible: false,
    reason: undo.reason ?? "snapshot unavailable",
    command,
    eventId
  };
}
function maybeWarnUndoCaptureGap(capture, io, command, undo) {
  if (!capture || capture.undoWarningIssued || !io || !undo) {
    return;
  }
  if (undo.eligible) {
    if (!undo.reason) {
      return;
    }
    capture.undoWarningIssued = true;
    io.err(`soda: warning: undo retention cleanup for command=${command} eventId=${capture.eventId} reason=${undo.reason}
`);
    return;
  }
  if (!shouldWarnForUndoCaptureGap(command, undo.reason, capture.argv)) {
    return;
  }
  capture.undoWarningIssued = true;
  const reason = undo.reason?.trim() || "undo snapshot capture failed";
  io.err(`soda: warning: undo forensic evidence for command=${command} eventId=${capture.eventId} reason=${reason}
`);
}
function shouldWarnForUndoCaptureGap(command, reason, argv = []) {
  if (!reason) {
    return false;
  }
  if (isUndoCaptureIntentionallySkipped(command, argv)) {
    return false;
  }
  const normalizedReason = reason.toLowerCase();
  if (command === "undo" || command === "redo" || command === "sidequest") {
    return false;
  }
  if (normalizedReason.includes("no worktree context") || normalizedReason.includes("captured after context build") || normalizedReason.includes("no-op") || normalizedReason.includes("no change") || normalizedReason.includes("no changes") || normalizedReason.includes("did not change") || normalizedReason.includes("non-undoable") || normalizedReason.includes("stream inspection") || command === "opened" && (normalizedReason.includes("manages the undo stack directly") || normalizedReason.includes("manage the undo stack directly"))) {
    return false;
  }
  return true;
}
function buildUndoCaptureGapMeta(capture, command) {
  if (!capture?.undo || capture.undo.eligible) {
    return void 0;
  }
  const reason = capture.undo.reason ?? "snapshot unavailable";
  if (!shouldWarnForUndoCaptureGap(command, reason, capture.argv)) {
    return void 0;
  }
  return { command, eventId: capture.eventId, reason };
}
function readRecoveryMeta(repoRoot, workspaceDir, worktree) {
  try {
    const head = readHeadDirect(repoRoot);
    let stream;
    if (worktree) {
      try {
        stream = currentStream(readStreams(workspaceDir), worktree);
      } catch {
        stream = void 0;
      }
    }
    return {
      repoRoot,
      workspaceDir,
      stream,
      sidequest: stream && stream !== DEFAULT_STREAM ? stream : void 0,
      head: head.sha ?? void 0,
      ref: head.ref
    };
  } catch {
    return { repoRoot, workspaceDir };
  }
}
function handleError(name, err, capture, io) {
  if (err instanceof SodaError) {
    io.out(formatErrorJson(name, err));
    writeJournalEnd(capture, {
      status: "error",
      exitCode: err.exitCode,
      errorMessage: err.message,
      error: journalErrorMeta(err)
    }, io);
    io.exit(err.exitCode);
    return;
  }
  const msg = err instanceof Error ? err.message : String(err);
  io.err(`soda: internal error: ${msg}
`);
  writeJournalEnd(capture, {
    status: "error",
    exitCode: 2,
    errorMessage: msg,
    error: journalErrorMeta(err)
  }, io);
  io.exit(2);
}
function journalErrorMeta(err) {
  if (!(err instanceof Error)) {
    return void 0;
  }
  const code = (
    /* SAFETY: asserted as { code?: unknown }. */
    err.code
  );
  return {
    name: err.name || "Error",
    code: isRuntimeString(code) ? code : void 0,
    stack: err.stack
  };
}
function resolveFileArg(arg, ctx) {
  if (arg.startsWith(DEPOT_PREFIX)) {
    return depotToWorkspace(arg, ctx.repoRoot);
  }
  if (path11.isAbsolute(arg)) {
    return arg;
  }
  return path11.resolve(ctx.globals.workingDir ?? process.cwd(), arg);
}
function toDepotPath(absPath, ctx) {
  return workspaceToDepot(absPath, ctx.repoRoot);
}
function repoRelative(absPath, ctx) {
  return path11.relative(ctx.repoRoot, absPath).split("\\").join("/");
}
function assertNotSymlink(p, displayPath) {
  let stat;
  try {
    stat = fs.lstatSync(p);
  } catch {
    return;
  }
  if (stat.isSymbolicLink()) {
    throw new SodaError({
      sdMessage: `${displayPath} - symbolic links are not supported.`,
      hint: "Use git directly for symlink changes."
    });
  }
}

export {
  readMeta,
  writeMeta,
  DEPOT_PREFIX,
  depotToWorkspace,
  depotToRepoRel,
  detectFileType,
  resolveFileType,
  previewAutoDiscoveredPending,
  autoDiscoverPending,
  emitAutoDiscoveryWarnings,
  streamDefaultDiscovery,
  isProtectedCleanPath,
  pruneEmptyDirs,
  refreshStaleCheckout,
  auditSidecarOpened,
  repairSidecarOpened,
  retireConsumedOpened,
  auditStaleOpened,
  repairStaleOpened,
  readUnsubmitTransaction,
  unsubmitBase,
  unsubmitMode,
  unsubmitRemovedCommitCount,
  unsubmitChangelist,
  writeUnsubmitTransaction,
  unsubmitPhaseAtLeast,
  hasConfiguredOrigin,
  assertUnsubmitRecoveryAccess,
  buildContext,
  readCarryJournal,
  writeCarryJournal,
  deleteCarryJournal,
  carryJournalExists,
  assertNoCarryJournal,
  withCarryGuard,
  withUnsubmitGuard,
  guardedMutation,
  readRecords,
  atomicWriteFileSync,
  ConfigResolver,
  parseConfigKey,
  readUndoHistory,
  scanUndoHygiene,
  reclaimUndoHygiene,
  undoLast,
  redoLast,
  assertInitialized,
  runCommand,
  runLiveReadCommand,
  runReadCommand,
  runTextReadCommand,
  runDiagnosticCommand,
  runMutatingCommand,
  runGlobalCommand,
  maybeWriteJournalSentinel,
  beginBlackboxCapture,
  writeJournalEnd,
  writeBlackboxEnd,
  resolveFileArg,
  toDepotPath,
  repoRelative,
  assertNotSymlink
};
