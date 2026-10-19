import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  resolveStreamIdentity
} from "./chunk-YBQ57KZ5.js";
import {
  STREAM_COMPACT_HARD_BLOB_BYTES,
  STREAM_COMPACT_WARN_BLOB_BYTES,
  listOversizedObjectsInRange
} from "./chunk-F5OWNPHN.js";
import {
  scanRecoveryArtifacts
} from "./chunk-7HWW5ZXF.js";
import {
  ensureWorkspaceFsParity,
  initializeOrAdopt,
  inspectWorkspaceFsParity
} from "./chunk-FDEHN3H2.js";
import "./chunk-SKXBSMAV.js";
import {
  reclaimReviewSessions
} from "./chunk-VM3VG2GU.js";
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  SIDEQUEST_METADATA_MAX_KEY_BYTES,
  SIDEQUEST_METADATA_MAX_PAIRS,
  SIDEQUEST_METADATA_MAX_TOTAL_BYTES,
  SIDEQUEST_METADATA_MAX_VALUE_BYTES,
  auditSidequestRoot,
  resolveSidequestRoot,
  validateSidequestMetadata
} from "./chunk-KXGLHKM5.js";
import {
  repoIdentity,
  sameRepoIdentity,
  tryRepoIdentity
} from "./chunk-FUS2ZEMR.js";
import {
  healPhantomDirtyPaths,
  phantomDirtyPaths
} from "./chunk-XRVT4HUR.js";
import "./chunk-ANZCHQB5.js";
import {
  auditMissingWorkspaceOpened,
  repairMissingWorkspaceOpened
} from "./chunk-CIQZB5VU.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  auditSidecarOpened,
  auditStaleOpened,
  readMeta,
  reclaimUndoHygiene,
  refreshStaleCheckout,
  repairSidecarOpened,
  repairStaleOpened,
  scanUndoHygiene,
  writeJournalEnd
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  caseCollidingEntries,
  createGitIgnoreMatcher,
  currentStream,
  dirtyCollisionVariant,
  discoverRegisteredTempResidue,
  firstCommit,
  inspectSchemaTrackedStores,
  inspectStreamsFile,
  isAncestor,
  listPersistentStoreDescriptors,
  migratePersistentStore,
  mutateGlobalSidequests,
  mutatePendingIfChanged,
  originUrl,
  persistentStoreDescriptor,
  profileDir,
  readGlobalSidequests,
  readIndexPathBlobs,
  readPending,
  readStreams,
  repairStreamsState,
  resetIndexToRef,
  worktreeListPorcelain
} from "./chunk-EV4QPXXP.js";
import {
  inspectGitInterlock
} from "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  findRepoRoot,
  readHeadDirect,
  repoWorkspaceDir,
  resolveGitDir,
  resolveRefDirect,
  worktreeName,
  worktreesRoot
} from "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  formatResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/doctor.ts
import path3 from "node:path";

// src/doctor/audit.ts
import os from "node:os";
import path from "node:path";
function sortIssues(issues) {
  return [...issues].sort((a, b) => {
    const byPath = a.path.localeCompare(b.path);
    if (byPath !== 0) {
      return byPath;
    }
    return a.kind.localeCompare(b.kind);
  });
}
function collectStructuralCanonicalDirs(root, ctx, scope) {
  const targetRoot = path.resolve(root);
  const basenames = /* @__PURE__ */ new Set();
  for (const descriptor of listPersistentStoreDescriptors()) {
    if (descriptor.scope !== scope) {
      continue;
    }
    for (const candidatePath of descriptor.resolvePaths(ctx)) {
      if (!candidatePath) {
        continue;
      }
      const resolvedPath = path.resolve(candidatePath);
      const relativePath = path.relative(targetRoot, resolvedPath);
      if (!relativePath || relativePath === "." || relativePath.startsWith("..") || path.isAbsolute(relativePath)) {
        continue;
      }
      const [topLevelDir] = relativePath.split(path.sep);
      if (topLevelDir && topLevelDir !== ".") {
        basenames.add(topLevelDir);
      }
    }
  }
  return [...basenames].sort();
}
function profileStructuralCanonicalDirs(homeDir) {
  const resolvedHomeDir = homeDir ?? os.homedir();
  const ctx = {
    workspaceDir: "/tmp/workspace",
    repoRoot: "/tmp/repo",
    homeDir: resolvedHomeDir
  };
  return collectStructuralCanonicalDirs(profileDir(resolvedHomeDir), ctx, "profile");
}
function repoStructuralCanonicalDirs(workspaceDir, repoRoot, homeDir) {
  const resolvedWorkspaceDir = path.resolve(workspaceDir);
  const resolvedRepoRoot = repoRoot ? path.resolve(repoRoot) : resolvedWorkspaceDir;
  const ctx = {
    workspaceDir: resolvedWorkspaceDir,
    repoRoot: resolvedRepoRoot,
    homeDir: homeDir ?? os.homedir()
  };
  return collectStructuralCanonicalDirs(resolvedWorkspaceDir, ctx, "workspace");
}
function describeStructuralIssue(absPath, direntName, childNames) {
  const hasContent = childNames.length > 0;
  const isLegacyBlackbox = direntName === "blackbox";
  if (isLegacyBlackbox) {
    return {
      detail: hasContent ? `legacy retired journal directory at ${absPath} contains content and can be removed by doctor fix` : `legacy retired journal directory at ${absPath} is empty and can be removed`,
      safeToFix: true
    };
  }
  return {
    detail: hasContent ? `unknown noncanonical directory ${direntName} contains content and can be removed by doctor fix` : `unknown noncanonical directory ${direntName} is empty and can be removed`,
    safeToFix: true
  };
}
function collectStructuralIssues(root, canonicalDirs) {
  if (!fs.existsSync(root)) {
    return [];
  }
  const stat = fs.statSync(root);
  if (!stat.isDirectory()) {
    return [];
  }
  const dirents = fs.readdirSync(root, { withFileTypes: true });
  const canonicalSet = new Set(canonicalDirs);
  const issues = [];
  for (const dirent of dirents) {
    if (!dirent.isDirectory()) {
      continue;
    }
    if (canonicalSet.has(dirent.name)) {
      continue;
    }
    const absPath = path.resolve(root, dirent.name);
    let childNames = [];
    try {
      childNames = fs.readdirSync(absPath);
    } catch {
      childNames = [];
    }
    const { detail, safeToFix } = describeStructuralIssue(absPath, dirent.name, childNames);
    issues.push({
      kind: "unknown-directory",
      path: absPath,
      detail,
      safeToFix
    });
  }
  return sortIssues(issues);
}
function resolveRepoRoot(repoRoot) {
  const start = repoRoot ?? process.cwd();
  try {
    return findRepoRoot(start);
  } catch {
    return null;
  }
}
function isEmptyDir(absPath) {
  if (!fs.existsSync(absPath)) {
    return true;
  }
  try {
    const stat = fs.statSync(absPath);
    if (!stat.isDirectory()) {
      return false;
    }
    return fs.readdirSync(absPath).length === 0;
  } catch {
    return false;
  }
}
function buildSidequestIssue(entry, kind, detail) {
  return {
    kind,
    path: path.resolve(entry.path),
    detail,
    safeToFix: isEmptyDir(path.resolve(entry.path)),
    entryName: entry.name,
    repoRoot: path.resolve(entry.repoRoot),
    state: entry.state
  };
}
function normalizeComparablePath(p) {
  const resolved = path.resolve(p);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}
function readGitWorktreePaths(repoRoot) {
  if (!fs.existsSync(repoRoot)) {
    return /* @__PURE__ */ new Set();
  }
  if (!fs.existsSync(path.join(repoRoot, ".git"))) {
    return /* @__PURE__ */ new Set();
  }
  const result = worktreeListPorcelain(repoRoot);
  if (result.status !== 0) {
    return /* @__PURE__ */ new Set();
  }
  const worktrees = /* @__PURE__ */ new Set();
  for (const line of result.stdout.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("worktree ")) {
      continue;
    }
    worktrees.add(path.resolve(trimmed.substring("worktree ".length).trim()));
  }
  return worktrees;
}
function auditOrphanedWorktreeLedgers(repoRoot) {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const worktreesDir = worktreesRoot(workspaceDir);
  if (!fs.existsSync(worktreesDir)) {
    return { reclaimable: [], retained: [] };
  }
  const stat = fs.statSync(worktreesDir);
  if (!stat.isDirectory()) {
    return { reclaimable: [], retained: [] };
  }
  const liveNames = /* @__PURE__ */ new Set();
  for (const name of Object.keys(readStreams(workspaceDir).current)) {
    liveNames.add(name);
  }
  for (const worktreePath of readGitWorktreePaths(repoRoot)) {
    try {
      liveNames.add(worktreeName(worktreePath));
    } catch {
      continue;
    }
  }
  if (fs.existsSync(path.join(repoRoot, ".git"))) {
    try {
      liveNames.add(worktreeName(repoRoot));
    } catch {
    }
  }
  const entries = fs.readdirSync(worktreesDir, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name).sort((left, right) => left.localeCompare(right));
  const reclaimable = [];
  const retained = [];
  for (const name of entries) {
    if (liveNames.has(name)) {
      continue;
    }
    const ledgerPath = path.resolve(path.join(worktreesDir, name));
    try {
      const pending = readPending(workspaceDir, name);
      const hasPendingFiles = Object.values(pending.changelists).some((changelist) => (changelist.files?.length ?? 0) > 0);
      if (hasPendingFiles) {
        retained.push({ name, path: ledgerPath, reason: "Pending changelist files remain in this ledger." });
      } else {
        reclaimable.push({ name, path: ledgerPath });
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      retained.push({ name, path: ledgerPath, reason: `Unreadable or corrupt pending state: ${message}` });
    }
  }
  const compareEntries = (left, right) => {
    const byPath = normalizeComparablePath(left.path).localeCompare(normalizeComparablePath(right.path));
    if (byPath !== 0) {
      return byPath;
    }
    return left.name.localeCompare(right.name);
  };
  return {
    reclaimable: reclaimable.sort(compareEntries),
    retained: retained.sort(compareEntries)
  };
}
function auditProfileSd(homeDir) {
  const root = profileDir(homeDir ?? os.homedir());
  const available = fs.existsSync(root) && fs.statSync(root).isDirectory();
  const canonicalDirs = profileStructuralCanonicalDirs(homeDir);
  return {
    root,
    available,
    issues: collectStructuralIssues(root, canonicalDirs)
  };
}
function auditRepoSd(repoRoot) {
  const resolvedRepoRoot = resolveRepoRoot(repoRoot);
  if (!resolvedRepoRoot) {
    return { root: null, available: false, issues: [] };
  }
  let workspaceDir;
  try {
    workspaceDir = repoWorkspaceDir(resolvedRepoRoot);
  } catch {
    return { root: null, available: false, issues: [] };
  }
  const canonicalDirs = repoStructuralCanonicalDirs(workspaceDir, resolvedRepoRoot);
  return {
    root: workspaceDir,
    available: true,
    issues: collectStructuralIssues(workspaceDir, canonicalDirs)
  };
}
function auditBrokenSidequests(homeDir, options = {}) {
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return { homeDir, issues: [] };
  }
  const issues = [];
  const targetRepoRoot = options.repoRoot ? normalizeComparablePath(options.repoRoot) : null;
  const entries = Object.values(registry.sidequests).filter((entry) => {
    if (entry.state !== "active" && entry.state !== "finishing") {
      return false;
    }
    return targetRepoRoot === null || normalizeComparablePath(entry.repoRoot) === targetRepoRoot;
  });
  for (const entry of entries) {
    const resolvedPath = path.resolve(entry.path);
    if (!fs.existsSync(resolvedPath)) {
      issues.push(
        buildSidequestIssue(entry, "missing-path", `sidequest worktree path is missing: ${entry.path}`)
      );
      continue;
    }
    const dotGit = path.join(resolvedPath, ".git");
    if (!fs.existsSync(dotGit)) {
      issues.push(
        buildSidequestIssue(entry, "missing-git", `sidequest worktree is missing .git: ${entry.path}`)
      );
      continue;
    }
    const repoRoot = path.resolve(entry.repoRoot);
    if (!fs.existsSync(repoRoot) || !fs.existsSync(path.join(repoRoot, ".git"))) {
      continue;
    }
    const worktreePaths = readGitWorktreePaths(repoRoot);
    if (!worktreePaths.has(resolvedPath)) {
      issues.push(
        buildSidequestIssue(entry, "missing-worktree", `sidequest worktree is absent from git worktree list: ${entry.path}`)
      );
    }
  }
  return { homeDir, issues: (
    /* SAFETY: asserted as SidequestIntegrityIssue[]. */
    sortIssues(issues)
  ) };
}

// src/doctor/repair.ts
function removeDirectory(absPath) {
  if (!fs.existsSync(absPath)) {
    return { ok: true };
  }
  try {
    const stat = fs.statSync(absPath);
    if (!stat.isDirectory()) {
      return { ok: false, error: "path is not a directory" };
    }
    fs.rmSync(absPath, { recursive: true, force: true });
    return { ok: true };
  } catch (err) {
    return { ok: false, error: `directory removal failed: ${/* SAFETY: asserted as Error. */
    err.message}` };
  }
}
async function repairProfileSd(input) {
  const homeDir = isRuntimeString(input) ? input : void 0;
  const audit = isRuntimeString(input) || input === void 0 ? auditProfileSd(homeDir) : input;
  const removed = [];
  const retained = [];
  const skipped = [];
  const errors = {};
  for (const issue of audit.issues) {
    if (issue.kind !== "unknown-directory") {
      continue;
    }
    if (!issue.safeToFix) {
      retained.push(issue.path);
      continue;
    }
    const removal = removeDirectory(issue.path);
    if (removal.ok) {
      removed.push(issue.path);
    } else {
      skipped.push(issue.path);
      errors[issue.path] = removal.error ?? "directory removal failed";
    }
  }
  return { removed, retained, skipped, errors };
}
async function repairRepoSd(input) {
  const repoRoot = isRuntimeString(input) ? input : void 0;
  const audit = isRuntimeString(input) || input === void 0 ? auditRepoSd(repoRoot) : input;
  const removed = [];
  const retained = [];
  const skipped = [];
  const errors = {};
  for (const issue of audit.issues) {
    if (issue.kind !== "unknown-directory") {
      continue;
    }
    if (!issue.safeToFix) {
      retained.push(issue.path);
      continue;
    }
    const removal = removeDirectory(issue.path);
    if (removal.ok) {
      removed.push(issue.path);
    } else {
      skipped.push(issue.path);
      errors[issue.path] = removal.error ?? "directory removal failed";
    }
  }
  return { removed, retained, skipped, errors };
}
async function repairBrokenSidequests(input) {
  const homeDir = isRuntimeString(input) ? input : input?.homeDir;
  const audit = isRuntimeString(input) || input === void 0 ? auditBrokenSidequests(homeDir) : input;
  const skipped = [];
  const safeIssues = audit.issues.filter((issue) => issue.safeToFix);
  if (safeIssues.length === 0) {
    return { removed: [], retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName), skipped: [], errors: {} };
  }
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: safeIssues.map((issue) => issue.entryName),
      errors: Object.fromEntries(safeIssues.map((issue) => [issue.entryName, "sidequest registry could not be read"]))
    };
  }
  const namesToDelete = Array.from(new Set(safeIssues.map((issue) => issue.entryName)));
  const existingNames = namesToDelete.filter((name) => registry.sidequests[name] !== void 0);
  if (existingNames.length === 0) {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: namesToDelete,
      errors: Object.fromEntries(namesToDelete.map((name) => [name, "sidequest registry entry was not present"]))
    };
  }
  try {
    await mutateGlobalSidequests(homeDir, (sidequests) => {
      for (const name of existingNames) {
        delete sidequests.sidequests[name];
      }
    });
  } catch {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: [...skipped, ...existingNames],
      errors: Object.fromEntries(existingNames.map((name) => [name, "sidequest registry update failed"]))
    };
  }
  return {
    removed: existingNames,
    retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
    skipped: namesToDelete.filter((name) => !existingNames.includes(name)),
    errors: Object.fromEntries(namesToDelete.filter((name) => !existingNames.includes(name)).map((name) => [name, "sidequest registry entry was not present"]))
  };
}

// src/doctor/identityBackfill.ts
import path2 from "node:path";
function resolveIdentity(repoRoot) {
  try {
    return tryRepoIdentity(repoRoot);
  } catch {
    return null;
  }
}
function auditSidequestIdentity(homeDir, repoRoot) {
  const hereIdentity = resolveIdentity(repoRoot);
  if (!hereIdentity) {
    return [];
  }
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return [];
  }
  const candidates = [];
  for (const entry of Object.values(registry.sidequests)) {
    if (entry.state !== "active" && entry.state !== "finishing") {
      continue;
    }
    if (entry.repoIdentity !== void 0) {
      continue;
    }
    const entryIdentity = resolveIdentity(path2.resolve(entry.repoRoot));
    if (entryIdentity && sameRepoIdentity(entryIdentity, hereIdentity)) {
      candidates.push({ entryName: entry.name, identity: String(entryIdentity) });
    }
  }
  return candidates.sort((a, b) => a.entryName.localeCompare(b.entryName));
}
async function repairSidequestIdentity(homeDir, repoRoot) {
  const candidates = auditSidequestIdentity(homeDir, repoRoot);
  if (candidates.length === 0) {
    return { backfilled: [] };
  }
  const identityByName = new Map(candidates.map((candidate) => [candidate.entryName, candidate.identity]));
  await mutateGlobalSidequests(homeDir, (registry) => {
    for (const [name, identity] of identityByName) {
      const entry = registry.sidequests[name];
      if (entry && entry.repoIdentity === void 0) {
        entry.repoIdentity = identity;
      }
    }
  });
  return { backfilled: [...identityByName.keys()].sort((a, b) => a.localeCompare(b)) };
}

// src/doctor/metadataHygiene.ts
function utf8Bytes(text) {
  return Buffer.byteLength(text, "utf8");
}
function classifyInvalid(entryName, metadata) {
  const findings = [];
  if (metadata === void 0) {
    return findings;
  }
  if (metadata === null || !isObjectOrNull(metadata) || Array.isArray(metadata)) {
    findings.push({
      entryName,
      className: "invalid-pair",
      detail: "metadata is not an object of string pairs"
    });
    return findings;
  }
  const entries = Object.entries(
    /* SAFETY: asserted as JsonObject. */
    metadata
  );
  if (entries.length === 0) {
    findings.push({
      entryName,
      className: "orphan-bag",
      detail: "empty metadata object should be omitted"
    });
    return findings;
  }
  let total = 0;
  let pairIssues = 0;
  for (const [key, value] of entries) {
    if (!isRuntimeString(key) || key.length === 0 || !isRuntimeString(value)) {
      pairIssues += 1;
      continue;
    }
    const keyBytes = utf8Bytes(key);
    const valueBytes = utf8Bytes(value);
    if (keyBytes > SIDEQUEST_METADATA_MAX_KEY_BYTES || valueBytes > SIDEQUEST_METADATA_MAX_VALUE_BYTES) {
      pairIssues += 1;
    }
    total += keyBytes + valueBytes;
  }
  if (pairIssues > 0) {
    findings.push({
      entryName,
      className: "invalid-pair",
      detail: `${pairIssues} metadata pair(s) are non-string or over per-key/per-value caps`
    });
  }
  if (entries.length > SIDEQUEST_METADATA_MAX_PAIRS || total > SIDEQUEST_METADATA_MAX_TOTAL_BYTES) {
    findings.push({
      entryName,
      className: "oversized-bag",
      detail: `metadata exceeds pair count or total byte budget`
    });
  }
  return findings;
}
function auditSidequestMetadata(homeDir) {
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return [];
  }
  const findings = [];
  for (const entry of Object.values(registry.sidequests)) {
    const entryFindings = classifyInvalid(entry.name, entry.metadata);
    if (entry.state === "orphaned" && entry.metadata !== void 0) {
      entryFindings.push({
        entryName: entry.name,
        className: "orphan-bag",
        detail: "orphaned sidequest still carries run metadata"
      });
    }
    findings.push(...entryFindings);
  }
  return findings.sort((a, b) => a.entryName.localeCompare(b.entryName) || a.className.localeCompare(b.className));
}
async function repairSidequestMetadata(homeDir) {
  const before = auditSidequestMetadata(homeDir);
  if (before.length === 0) {
    return { repaired: [], findings: [] };
  }
  const repaired = /* @__PURE__ */ new Set();
  await mutateGlobalSidequests(homeDir, (registry) => {
    for (const finding of before) {
      const entry = registry.sidequests[finding.entryName];
      if (!entry) {
        continue;
      }
      if (finding.className === "orphan-bag") {
        delete entry.metadata;
        repaired.add(entry.name);
        continue;
      }
      if (entry.metadata === void 0) {
        continue;
      }
      if (!isObjectOrNull(entry.metadata) || Array.isArray(entry.metadata)) {
        delete entry.metadata;
        repaired.add(entry.name);
        continue;
      }
      const cleaned = {};
      for (const [key, value] of Object.entries(entry.metadata)) {
        if (!isRuntimeString(key) || key.length === 0 || !isRuntimeString(value)) {
          continue;
        }
        if (utf8Bytes(key) > SIDEQUEST_METADATA_MAX_KEY_BYTES) {
          continue;
        }
        if (utf8Bytes(value) > SIDEQUEST_METADATA_MAX_VALUE_BYTES) {
          continue;
        }
        cleaned[key] = value;
      }
      let candidate = cleaned;
      while (true) {
        const validated = validateSidequestMetadata(candidate);
        if (validated.ok) {
          if (validated.metadata === void 0) {
            delete entry.metadata;
          } else {
            entry.metadata = validated.metadata;
          }
          repaired.add(entry.name);
          break;
        }
        const keys = Object.keys(candidate).sort((a, b) => a.localeCompare(b));
        if (keys.length === 0) {
          delete entry.metadata;
          repaired.add(entry.name);
          break;
        }
        delete candidate[keys[keys.length - 1]];
        candidate = { ...candidate };
      }
    }
  });
  return {
    repaired: [...repaired].sort((a, b) => a.localeCompare(b)),
    findings: before
  };
}

// src/commands/doctor.ts
function describeStructureIssues(issues) {
  if (issues.length === 0) {
    return "";
  }
  return issues.map((issue) => `${issue.path} (${issue.detail})`).join("; ");
}
function summarizeStructureIssues(label, issues) {
  if (issues.length === 0) {
    return `${label} layout is healthy`;
  }
  return `${issues.length} ${label} issue(s): ${describeStructureIssues(issues)}`;
}
function summarizeStructureRepair(label, issues, repair) {
  const detailParts = [`${label}: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`];
  const issueByPath = new Map(issues.map((issue) => [issue.path, issue]));
  const removedDetails = repair.removed.map((issuePath) => {
    const issue = issueByPath.get(issuePath);
    return `${issuePath}: ${issue?.detail ?? "removed"}`;
  });
  if (removedDetails.length > 0) {
    detailParts.push(`removed ${removedDetails.join("; ")}`);
  }
  const retainedDetails = repair.retained.map((issuePath) => {
    const issue = issueByPath.get(issuePath);
    return `${issuePath}: ${issue?.detail ?? "retained"}`;
  });
  if (retainedDetails.length > 0) {
    detailParts.push(`retained ${retainedDetails.join("; ")}`);
  }
  const skippedDetails = repair.skipped.map((issuePath) => `${issuePath}: could not be removed`);
  if (skippedDetails.length > 0) {
    detailParts.push(`skipped ${skippedDetails.join("; ")}`);
  }
  const detail = detailParts.join(" | ");
  const hint = retainedDetails.length > 0 ? `manual action required: ${retainedDetails.join("; ")}. Remove the retained path after emptying it or move it to a supported location, then re-run \`sd doctor fix\`.` : void 0;
  return { detail, hint };
}
function structureIssueRecords(name, issues) {
  return issues.map((issue) => ({
    recordType: "issue",
    name,
    ok: false,
    issueKind: issue.kind,
    path: issue.path,
    detail: issue.detail,
    action: "run sd doctor fix"
  }));
}
function structureRepairRecords(name, issues, repair) {
  return issues.map((issue) => {
    let fixStatus = "retained";
    let ok = false;
    let action = "manual action required";
    let error;
    if (repair.removed.includes(issue.path)) {
      fixStatus = "removed";
      ok = true;
      action = "removed";
    } else if (repair.skipped.includes(issue.path)) {
      fixStatus = "failed";
      action = "retry after clearing filesystem blocker";
      error = "could not remove directory";
    }
    return {
      recordType: "issue",
      name,
      ok,
      issueKind: issue.kind,
      path: issue.path,
      detail: issue.detail,
      action,
      fixStatus,
      error
    };
  });
}
function sidequestRootRecords(audit, fix) {
  const paths = fix ? [...audit.removed, ...audit.retained] : audit.reclaimable;
  return paths.map((issuePath) => {
    const removed = audit.removed.includes(issuePath);
    const retained = audit.retained.includes(issuePath);
    return {
      recordType: "issue",
      name: "sidequest-root",
      ok: fix ? removed : false,
      issueKind: "reclaimable-directory",
      path: issuePath,
      detail: fix ? "sidequest root directory repair result" : "sidequest root directory can be reclaimed",
      action: fix ? removed ? "removed" : "close the process holding this directory open; soda auto-reclaims it at the next `sd sidequest start`" : "run sd doctor fix",
      fixStatus: fix ? removed ? "removed" : retained ? "failed" : "skipped" : void 0,
      error: fix && retained ? "a live process is holding a file in this directory open, so it cannot be removed yet" : void 0
    };
  });
}
function staleOpenedRecords(records, fix) {
  return records.map((record) => ({
    recordType: "issue",
    name: "stale-opened",
    ok: fix,
    issueKind: "stale-opened",
    path: record.workspacePath,
    detail: `${record.depotPath} in change ${record.clName} is stale opened metadata`,
    action: fix ? "removed" : "run sd doctor fix",
    fixStatus: fix ? "removed" : void 0
  }));
}
async function checkWorktreeLedgers(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "worktree-ledger", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  let inspection;
  try {
    inspection = inspectStreamsFile(workspaceDir);
  } catch (error) {
    const errorMessage = error instanceof Error ? error.message : String(error);
    return {
      name: "worktree-ledger",
      ok: true,
      detail: `worktree-ledger audit skipped: workspace stream store could not be inspected; persistent-state diagnostics own this error (${errorMessage})`
    };
  }
  if (inspection.legacySchemaVersion !== null) {
    return {
      name: "worktree-ledger",
      ok: true,
      detail: `worktree-ledger audit skipped: streams.json uses legacy schema version ${inspection.legacySchemaVersion}; ledger audit waits for stream schema repair`
    };
  }
  const audit = auditOrphanedWorktreeLedgers(repoRoot);
  if (audit.reclaimable.length === 0 && audit.retained.length === 0) {
    return { name: "worktree-ledger", ok: true, detail: "no orphan worktree ledgers" };
  }
  if (!fix) {
    const records2 = [
      ...audit.reclaimable.map((entry) => ({
        recordType: "issue",
        name: "worktree-ledger",
        ok: false,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `reclaimable orphan worktree ledger at ${entry.path}; remove it with sd doctor fix`,
        action: "run sd doctor fix to remove this reclaimable ledger"
      })),
      ...audit.retained.map((entry) => ({
        recordType: "issue",
        name: "worktree-ledger",
        ok: false,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `retained orphan worktree ledger at ${entry.path}; pending changelist files remain and it requires manual inspection`,
        action: "inspect the pending changelist work and remove this ledger manually",
        hint: entry.reason
      }))
    ];
    return {
      name: "worktree-ledger",
      ok: false,
      detail: `${audit.reclaimable.length} reclaimable orphan worktree ledger(s); ${audit.retained.length} retained pending-bearing ledger(s)`,
      hint: "run `sd doctor fix` to remove reclaimable orphan ledgers; retained ledgers need manual inspection",
      records: records2
    };
  }
  const records = [];
  let removed = 0;
  let failed = 0;
  for (const entry of audit.reclaimable) {
    try {
      fs.rmSync(entry.path, { recursive: true, force: true });
      removed += 1;
      records.push({
        recordType: "fix",
        name: "worktree-ledger",
        ok: true,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `removed orphan worktree ledger at ${entry.path}`,
        action: "removed",
        fixStatus: "removed"
      });
    } catch (error) {
      failed += 1;
      const errorMessage = error instanceof Error ? error.message : String(error);
      records.push({
        recordType: "fix",
        name: "worktree-ledger",
        ok: false,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `failed to remove orphan worktree ledger at ${entry.path}: ${errorMessage}`,
        action: "manual action required",
        fixStatus: "failed",
        error: errorMessage
      });
    }
  }
  for (const entry of audit.retained) {
    records.push({
      recordType: "fix",
      name: "worktree-ledger",
      ok: false,
      issueKind: "orphaned-worktree-ledger",
      path: entry.path,
      detail: `retained orphan worktree ledger at ${entry.path}; pending changelist files remain so it was not removed`,
      action: "manual inspection required; retain pending work",
      fixStatus: "retained",
      hint: entry.reason
    });
  }
  const ok = removed === audit.reclaimable.length && failed === 0 && audit.retained.length === 0;
  const detailParts = [];
  if (removed > 0) {
    detailParts.push(`removed ${removed} reclaimable ledger(s)`);
  }
  if (audit.retained.length > 0) {
    detailParts.push(`retained ${audit.retained.length} pending-bearing ledger(s)`);
  }
  if (failed > 0) {
    detailParts.push(`failed ${failed} removal(s)`);
  }
  const detail = detailParts.length > 0 ? detailParts.join("; ") : "no orphan worktree ledgers";
  const hint = audit.retained.length > 0 || failed > 0 ? "some orphan worktree ledgers still require manual inspection or retry after a filesystem error" : void 0;
  return {
    name: "worktree-ledger",
    ok,
    detail,
    hint,
    records
  };
}
function checkNode() {
  const major = parseInt(process.versions.node.split(".")[0], 10);
  if (major < 22) {
    return {
      name: "node",
      ok: false,
      detail: `Node ${process.versions.node} (need >=22)`,
      hint: "Install Node 22 or later from https://nodejs.org"
    };
  }
  return { name: "node", ok: true, detail: `Node ${process.versions.node}` };
}
async function checkProfileSdStructure(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  const audit = auditProfileSd(homeDir);
  if (!audit.available) {
    return { name: "profile-sd-structure", ok: true, detail: "profile sd layout not present; skipped" };
  }
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "profile-sd-structure", ok: true, detail: "profile sd layout is healthy" };
    }
    return {
      name: "profile-sd-structure",
      ok: false,
      detail: summarizeStructureIssues("profile sd structure", audit.issues),
      hint: "run `sd doctor fix` to remove safe stray directories; retained paths may need manual action",
      records: structureIssueRecords("profile-sd-structure", audit.issues)
    };
  }
  const repair = await repairProfileSd(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const summary = summarizeStructureRepair("profile sd structure", audit.issues, repair);
  const result = {
    name: "profile-sd-structure",
    ok,
    detail: summary.detail
  };
  if (!ok) {
    result.hint = summary.hint ?? "some profile ~/.sd structure issues could not be removed safely";
  }
  result.records = structureRepairRecords("profile-sd-structure", audit.issues, repair);
  return result;
}
async function checkRepoSdStructure(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-sd-structure", ok: true, detail: "not in a repo; skipped" };
  }
  const audit = auditRepoSd(repoRoot);
  if (!audit.available) {
    return { name: "repo-sd-structure", ok: true, detail: "repo sd workspace not present; skipped" };
  }
  const issues = audit.issues.filter((issue) => path3.basename(issue.path) !== "journal");
  const filteredAudit = { ...audit, issues };
  if (!fix) {
    if (issues.length === 0) {
      return { name: "repo-sd-structure", ok: true, detail: "repo sd layout is healthy" };
    }
    return {
      name: "repo-sd-structure",
      ok: false,
      detail: summarizeStructureIssues("repo sd structure", issues),
      hint: "run `sd doctor fix` to remove safe stray directories; retained paths may need manual action",
      records: structureIssueRecords("repo-sd-structure", issues)
    };
  }
  const repair = await repairRepoSd(filteredAudit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const summary = summarizeStructureRepair("repo sd structure", issues, repair);
  const result = {
    name: "repo-sd-structure",
    ok,
    detail: summary.detail
  };
  if (!ok) {
    result.hint = summary.hint ?? "some repo .sd structure issues could not be removed safely";
  }
  result.records = structureRepairRecords("repo-sd-structure", issues, repair);
  return result;
}
async function checkSidequestIntegrity(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-integrity", ok: true, detail: "not in a repo; skipped" };
  }
  const audit = auditBrokenSidequests(homeDir, { repoRoot });
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "sidequest-integrity", ok: true, detail: "no broken active sidequest worktree bookkeeping" };
    }
    return {
      name: "sidequest-integrity",
      ok: false,
      detail: `${audit.issues.length} broken active sidequest worktree issue(s)`,
      hint: "run `sd doctor fix` to remove stale sidequest bookkeeping"
    };
  }
  const repair = await repairBrokenSidequests(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const result = {
    name: "sidequest-integrity",
    ok,
    detail: `active sidequest worktree integrity: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`
  };
  if (!ok) {
    result.hint = "some broken sidequest entries could not be removed safely";
  }
  return result;
}
async function checkSidequestIdentity(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-identity", ok: true, detail: "not in a repo; skipped" };
  }
  const candidates = auditSidequestIdentity(homeDir, repoRoot);
  if (!fix) {
    if (candidates.length === 0) {
      return { name: "sidequest-identity", ok: true, detail: "all active sidequests carry a repo identity" };
    }
    return {
      name: "sidequest-identity",
      ok: false,
      detail: `${candidates.length} active sidequest(s) missing a repo identity backlink`,
      hint: "run `sd doctor fix` to backfill the repo identity so `sd sidequest` can resolve them",
      records: candidates.map((candidate) => ({
        recordType: "issue",
        name: "sidequest-identity",
        ok: false,
        path: candidate.entryName,
        detail: `sidequest ${candidate.entryName} is missing repoIdentity and is hidden from sd sidequest resolution`,
        action: "run `sd doctor fix` to backfill it"
      }))
    };
  }
  const repair = await repairSidequestIdentity(homeDir, repoRoot);
  return {
    name: "sidequest-identity",
    ok: true,
    detail: `backfilled repo identity for ${repair.backfilled.length} sidequest(s)`,
    records: repair.backfilled.map((entryName) => ({
      recordType: "fix",
      name: "sidequest-identity",
      ok: true,
      path: entryName,
      detail: "backfilled missing repoIdentity from the entry's repoRoot",
      fixStatus: "fixed"
    }))
  };
}
async function checkSidequestMetadata(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  const findings = auditSidequestMetadata(homeDir);
  if (!fix) {
    if (findings.length === 0) {
      return { name: "sidequest-metadata", ok: true, detail: "sidequest metadata bags are valid" };
    }
    return {
      name: "sidequest-metadata",
      ok: false,
      detail: `${findings.length} sidequest metadata finding(s)`,
      hint: "run `sd doctor fix` to drop invalid pairs and clear orphan bags",
      records: findings.map((finding) => ({
        recordType: "issue",
        name: "sidequest-metadata",
        ok: false,
        path: finding.entryName,
        detail: `${finding.className}: ${finding.detail}`,
        action: "run `sd doctor fix` to repair metadata"
      }))
    };
  }
  const repair = await repairSidequestMetadata(homeDir);
  return {
    name: "sidequest-metadata",
    ok: true,
    detail: `repaired metadata on ${repair.repaired.length} sidequest(s)`,
    records: repair.repaired.map((entryName) => ({
      recordType: "fix",
      name: "sidequest-metadata",
      ok: true,
      path: entryName,
      detail: "dropped invalid/oversized metadata pairs or cleared orphan bags",
      fixStatus: "fixed"
    }))
  };
}
function schemaAction(descriptor, status, fix) {
  if (status === "future") {
    return "upgrade soda";
  }
  if (status === "unreadable") {
    return fix ? "restore or repair manually" : "repair manually";
  }
  if (descriptor.doctorAction === "migrate" || descriptor.doctorAction === "repair") {
    return fix ? "manual action required" : "run sd doctor fix";
  }
  return fix ? "manual action required" : "inspect and repair manually";
}
function schemaHint(descriptor, status, fix) {
  if (status === "future") {
    return "upgrade soda to read this newer persistent state";
  }
  if (status === "unreadable") {
    return "restore from backup or repair the unreadable state manually";
  }
  if (descriptor.doctorAction === "migrate") {
    return fix ? "automatic migration did not finish cleanly; repair this store manually" : "run `sd doctor fix` to migrate this store";
  }
  if (descriptor.doctorAction === "repair") {
    return fix ? "automatic repair did not finish cleanly; inspect this store manually" : "run `sd doctor fix` to repair this store";
  }
  return "manual repair is required for this store";
}
var REGISTERED_TEMP_RESIDUE_GRACE_MS = 5 * 6e4;
async function checkRegisteredTempResidue(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot;
  let workspaceDir;
  let wtName;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
    wtName = worktreeName(repoRoot);
  } catch {
    repoRoot = void 0;
    workspaceDir = void 0;
    wtName = void 0;
  }
  const ctx = { homeDir, repoRoot, workspaceDir, wtName };
  const residues = discoverRegisteredTempResidue(ctx);
  if (residues.length === 0) {
    return { name: "registered-temp-residue", ok: true, detail: "no registered atomic temp residue" };
  }
  const nowMs = Date.now();
  const records = [];
  let stale = 0;
  let manual = 0;
  let failed = 0;
  let removed = 0;
  for (const residue of residues) {
    const descriptor = persistentStoreDescriptor(residue.descriptorId);
    const ownsPath = descriptor.ownsPath;
    if (descriptor.doctorAction !== "prune" || !ownsPath || !ownsPath(residue.path, ctx)) {
      manual += 1;
      records.push({
        recordType: "issue",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `registered atomic temp residue at ${residue.path} requires manual action`,
        action: "manual action required"
      });
      continue;
    }
    let mtimeMs;
    try {
      mtimeMs = fs.statSync(residue.path).mtimeMs;
    } catch (error) {
      const code = (
        /* SAFETY: asserted as NodeJS.ErrnoException | null. */
        error?.code
      );
      if (code === "ENOENT") {
        continue;
      }
      failed += 1;
      const errorMessage = error instanceof Error ? error.message : String(error);
      records.push({
        recordType: "issue",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `failed to inspect registered atomic temp residue at ${residue.path}: ${errorMessage}`,
        action: "manual action required"
      });
      continue;
    }
    if (nowMs - mtimeMs < REGISTERED_TEMP_RESIDUE_GRACE_MS) {
      continue;
    }
    if (!fix) {
      stale += 1;
      records.push({
        recordType: "issue",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `registered atomic temp residue at ${residue.path}`,
        action: "run sd doctor fix"
      });
      continue;
    }
    try {
      fs.unlinkSync(residue.path);
      removed += 1;
      records.push({
        recordType: "fix",
        name: "registered-temp-residue",
        ok: true,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `removed registered atomic temp residue at ${residue.path}`,
        action: "removed",
        fixStatus: "removed"
      });
    } catch (error) {
      const code = (
        /* SAFETY: asserted as NodeJS.ErrnoException | null. */
        error?.code
      );
      if (code === "ENOENT") {
        removed += 1;
        records.push({
          recordType: "fix",
          name: "registered-temp-residue",
          ok: true,
          issueKind: "registered-temp-residue",
          path: residue.path,
          detail: `registered atomic temp residue at ${residue.path} was already removed`,
          action: "removed",
          fixStatus: "removed"
        });
        continue;
      }
      failed += 1;
      const errorMessage = error instanceof Error ? error.message : String(error);
      records.push({
        recordType: "fix",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `failed to remove registered atomic temp residue at ${residue.path}: ${errorMessage}`,
        action: "manual action required",
        fixStatus: "failed",
        error: errorMessage
      });
    }
  }
  const ok = stale === 0 && manual === 0 && failed === 0;
  const summaryParts = [];
  if (removed > 0) {
    summaryParts.push(`removed ${removed} registered atomic temp residue file(s)`);
  }
  if (stale > 0) {
    summaryParts.push(`${stale} registered atomic temp residue file(s) to reclaim`);
  }
  if (manual > 0) {
    summaryParts.push(`${manual} require manual action`);
  }
  if (failed > 0) {
    summaryParts.push(`${failed} could not be removed`);
  }
  return {
    name: "registered-temp-residue",
    ok,
    detail: summaryParts.length > 0 ? summaryParts.join("; ") : "no registered atomic temp residue requires action",
    records
  };
}
async function checkUndoHygiene(globals, fix, onProgress) {
  let workspaceDir;
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "undo-hygiene", ok: true, detail: "not in a repo; skipped" };
  }
  if (fix) {
    const reclaim = reclaimUndoHygiene(workspaceDir, { onProgress });
    const ok2 = reclaim.acquired && reclaim.errors.length === 0;
    const reclaimedSomething = reclaim.removedObjects > 0 || reclaim.reclaimedBytes > 0;
    const detail2 = reclaim.acquired ? `undo hygiene: removed ${reclaim.removedObjects} object(s), reclaimed ${reclaim.reclaimedBytes} byte(s)` : "undo hygiene: writer lease is active; no objects removed";
    if (ok2 && !reclaimedSomething) {
      return { name: "undo-hygiene", ok: true, detail: detail2 };
    }
    const record2 = {
      recordType: "fix",
      name: "undo-hygiene",
      ok: ok2,
      issueKind: ok2 ? void 0 : "undo-hygiene",
      detail: detail2,
      action: ok2 ? "removed grace-expired unreachable undo residue" : "retry sd doctor fix",
      fixStatus: ok2 ? "fixed" : "blocked",
      orphanDirs: reclaim.scan.orphanSnapshotDirs,
      pendingOrphanDirs: reclaim.scan.pendingOrphanSnapshotDirs,
      staleTempFiles: reclaim.scan.staleTempFiles,
      pendingTempFiles: reclaim.scan.pendingTempFiles,
      reclaimedBytes: reclaim.reclaimedBytes
    };
    if (reclaim.errors.length > 0) {
      record2.error = reclaim.errors.join("; ");
    }
    return { name: "undo-hygiene", ok: ok2, detail: record2.detail, records: [record2] };
  }
  const scan = scanUndoHygiene(workspaceDir, { onProgress });
  const ok = scan.orphanSnapshotDirs === 0 && scan.staleTempFiles === 0;
  const detail = `undo hygiene: ${scan.orphanSnapshotDirs} orphan snapshot dir(s), ${scan.staleTempFiles} stale temp file(s) to reclaim`;
  if (ok) {
    return { name: "undo-hygiene", ok: true, detail };
  }
  const record = {
    recordType: "issue",
    name: "undo-hygiene",
    ok: false,
    issueKind: "undo-hygiene",
    detail,
    action: "run `sd doctor fix`",
    orphanDirs: scan.orphanSnapshotDirs,
    pendingOrphanDirs: scan.pendingOrphanSnapshotDirs,
    staleTempFiles: scan.staleTempFiles,
    pendingTempFiles: scan.pendingTempFiles
  };
  return { name: "undo-hygiene", ok: false, detail: record.detail, records: [record] };
}
async function checkPersistentStateSchemas(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot;
  let workspaceDir;
  let wtName;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
    wtName = worktreeName(repoRoot);
  } catch {
    repoRoot = void 0;
    workspaceDir = void 0;
    wtName = void 0;
  }
  const ctx = { homeDir, repoRoot, workspaceDir, wtName };
  const tracked = inspectSchemaTrackedStores(ctx, { skipIds: ["workspace-streams"] });
  const problems = tracked.filter(({ inspection }) => inspection.status !== "absent" && inspection.status !== "current" && inspection.status !== "unversioned");
  if (!fix) {
    if (problems.length === 0) {
      return { name: "persistent-state-schema", ok: true, detail: "registered persistent state schemas are current" };
    }
    return {
      name: "persistent-state-schema",
      ok: false,
      detail: `${problems.length} registered persistent store(s) need schema attention`,
      hint: "run `sd doctor fix` to migrate doctor-owned stores and inspect any remaining manual repairs",
      records: problems.map(({ descriptor, inspection }) => ({
        recordType: "issue",
        name: "persistent-state-schema",
        ok: false,
        issueKind: descriptor.id,
        path: inspection.path ?? void 0,
        detail: inspection.detail,
        action: schemaAction(descriptor, inspection.status, false),
        hint: schemaHint(descriptor, inspection.status, false)
      }))
    };
  }
  const records = [];
  let migrated = 0;
  let unresolved = 0;
  for (const problem of problems) {
    const { descriptor } = problem;
    let inspection = problem.inspection;
    if ((inspection.status === "legacy" || inspection.status === "mixed") && descriptor.migrate) {
      try {
        const migration = migratePersistentStore(descriptor.id, ctx);
        inspection = descriptor.inspect(ctx);
        if (inspection.status === "current" || inspection.status === "absent" || inspection.status === "unversioned") {
          migrated += migration?.changed ? 1 : 0;
          records.push({
            recordType: "fix",
            name: "persistent-state-schema",
            ok: true,
            issueKind: descriptor.id,
            path: migration?.path ?? inspection.path ?? void 0,
            detail: migration?.detail ?? inspection.detail,
            action: "migrated",
            fixStatus: migration?.changed ? "migrated" : "noop"
          });
          continue;
        }
      } catch (err) {
        inspection = {
          ...inspection,
          status: "unreadable",
          detail: err instanceof Error ? err.message : String(err)
        };
      }
    }
    unresolved += 1;
    records.push({
      recordType: "issue",
      name: "persistent-state-schema",
      ok: false,
      issueKind: descriptor.id,
      path: inspection.path ?? void 0,
      detail: inspection.detail,
      action: schemaAction(descriptor, inspection.status, true),
      hint: schemaHint(descriptor, inspection.status, true),
      fixStatus: descriptor.migrate ? "failed" : void 0
    });
  }
  if (records.length === 0) {
    return { name: "persistent-state-schema", ok: true, detail: "registered persistent state schemas are current" };
  }
  return {
    name: "persistent-state-schema",
    ok: unresolved === 0,
    detail: `persistent state schema repair: migrated ${migrated}, unresolved ${unresolved}`,
    hint: unresolved === 0 ? void 0 : "some registered persistent state still needs manual repair or a newer soda",
    records
  };
}
async function checkReviewSessions(globals, fix) {
  let workspaceDir;
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "review-sessions", ok: true, detail: "no soda workspace in scope for review sessions" };
  }
  if (!workspaceDir || !fs.existsSync(workspaceDir)) {
    return { name: "review-sessions", ok: true, detail: "no soda workspace in scope for review sessions" };
  }
  const result = reclaimReviewSessions({ workspaceDir, fix });
  const reclaimable = result.deadCount + result.malformedCount;
  if (reclaimable === 0 && result.failed.length === 0) {
    return {
      name: "review-sessions",
      ok: true,
      detail: `review sessions healthy: ${result.liveCount} live`
    };
  }
  const records = result.items.filter((item) => item.action === "dispose-dead" || item.action === "remove-malformed").map((item) => {
    const removed = result.removed.includes(item.sessionId);
    const failed = result.failed.includes(item.sessionId);
    return {
      recordType: "issue",
      name: "review-sessions",
      ok: removed,
      issueKind: item.action,
      path: item.path,
      detail: item.detail,
      action: fix ? removed ? "removed" : failed ? "retry after clearing filesystem blocker" : "manual action required" : "run sd doctor fix",
      fixStatus: fix ? removed ? "removed" : failed ? "failed" : void 0 : void 0
    };
  });
  if (fix) {
    const unresolved = reclaimable - result.removed.length + result.failed.length;
    return {
      name: "review-sessions",
      ok: unresolved === 0 && result.failed.length === 0,
      detail: `review sessions reclaim: removed ${result.removed.length}, failed ${result.failed.length}`,
      hint: result.failed.length > 0 ? `could not reclaim: ${result.failed.join(", ")}` : void 0,
      records
    };
  }
  return {
    name: "review-sessions",
    ok: false,
    detail: `review sessions reclaim needed: ${result.deadCount} dead runtime(s), ${result.malformedCount} malformed`,
    hint: "run `sd doctor fix` to dispose dead review sessions and remove malformed session dirs",
    records
  };
}
async function runChecks(globals, fix, onProgress, only) {
  const runners = [
    { name: "node", run: () => checkNode() },
    { name: "profile-sd-structure", run: () => checkProfileSdStructure(globals, fix) },
    { name: "repo-sd-structure", run: () => checkRepoSdStructure(globals, fix) },
    { name: "registered-temp-residue", run: () => checkRegisteredTempResidue(globals, fix) },
    { name: "review-sessions", run: () => checkReviewSessions(globals, fix) },
    { name: "undo-hygiene", run: () => checkUndoHygiene(globals, fix, onProgress) },
    { name: "persistent-state-schema", run: () => checkPersistentStateSchemas(globals, fix) },
    { name: "repo-meta", run: () => checkRepoMeta(globals, fix) },
    { name: "repo-identity", run: () => checkRepoIdentity(globals, fix) },
    { name: "workspace-fs-parity", run: () => checkWorkspaceFsParity(globals, fix) },
    { name: "sidequest-identity", run: () => checkSidequestIdentity(globals, fix) },
    { name: "sidequest-metadata", run: () => checkSidequestMetadata(globals, fix) },
    { name: "sidequest-integrity", run: () => checkSidequestIntegrity(globals, fix) },
    { name: "worktree-ledger", run: () => checkWorktreeLedgers(globals, fix) },
    { name: "sidequest-root", run: () => checkSidequestRoot(globals, fix) },
    { name: "perf-reports", run: () => checkPerfReports(globals, fix) },
    { name: "stale-opened", run: () => checkStaleOpened(globals, fix) },
    { name: "sidecar-opened", run: () => checkSidecarOpened(globals, fix) },
    { name: "missing-workspace-opened", run: () => checkMissingWorkspaceOpened(globals, fix) },
    { name: "phantom-dirty", run: () => checkPhantomDirty(globals, fix) },
    { name: "case-collision", run: () => checkCaseCollision(globals, fix) },
    { name: "git-index", run: () => checkGitIndex(globals, fix) },
    { name: "ignored-opened", run: () => checkIgnoredOpened(globals, fix) },
    { name: "git-interlock", run: () => checkGitInterlock(globals, fix) },
    { name: "semantic-recovery", run: () => checkSemanticRecovery(globals, fix) },
    { name: "oversized-publish-range", run: () => checkOversizedPublishRange(globals) }
  ];
  const selected = only?.length ? runners.filter((runner) => only.includes(runner.name)) : runners;
  if (only?.length) {
    const known = new Set(runners.map((runner) => runner.name));
    const missing = only.filter((name) => !known.has(name));
    if (missing.length > 0) {
      throw new Error(`unknown doctor check name(s): ${missing.join(", ")}`);
    }
  }
  const checks = [];
  for (const runner of selected) {
    checks.push(await runner.run());
  }
  return checks;
}
async function checkOversizedPublishRange(globals) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "oversized-publish-range", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const head = readHeadDirect(repoRoot);
  if (!head.sha) {
    return { name: "oversized-publish-range", ok: true, detail: "unborn HEAD; skipped" };
  }
  const base = resolvePublishBaseTipFs(repoRoot, workspaceDir, head.sha, head.ref);
  if (!base) {
    return {
      name: "oversized-publish-range",
      ok: true,
      detail: "no upstream/base tip to compare; skipped",
      hint: "bind a remote branch or pass -b to sd stream compact when collapsing history"
    };
  }
  if (base === head.sha) {
    return { name: "oversized-publish-range", ok: true, detail: "publish range is empty" };
  }
  if (!isAncestor(base, head.sha, repoRoot)) {
    return {
      name: "oversized-publish-range",
      ok: false,
      detail: `upstream tip ${base.slice(0, 12)} is not an ancestor of HEAD`,
      hint: "sd pull to reconcile before publish, or sd stream compact -b <rev> only after ancestry is valid"
    };
  }
  const oversized = listOversizedObjectsInRange(base, head.sha, repoRoot, STREAM_COMPACT_WARN_BLOB_BYTES);
  if (oversized.length === 0) {
    return {
      name: "oversized-publish-range",
      ok: true,
      detail: `no blobs >= ${STREAM_COMPACT_WARN_BLOB_BYTES} bytes in ${base.slice(0, 12)}..${head.sha.slice(0, 12)}`
    };
  }
  const blocking = oversized.filter((o) => o.bytes >= STREAM_COMPACT_HARD_BLOB_BYTES);
  const ok = blocking.length === 0;
  return {
    name: "oversized-publish-range",
    ok,
    detail: `${oversized.length} large blob(s) in publish range (${blocking.length} >= ${STREAM_COMPACT_HARD_BLOB_BYTES} bytes)`,
    hint: 'sd stream compact -n -b <upstream> then sd stream compact -d "\u2026" to collapse the ahead range onto the tip tree',
    records: oversized.slice(0, 20).map((o) => ({
      recordType: "issue",
      name: o.path || o.oid.slice(0, 12),
      ok: o.severity !== "block",
      detail: `${o.bytes} bytes (${o.severity}) oid=${o.oid.slice(0, 12)} path=${o.path || "(object)"}`,
      action: "sd stream compact",
      hint: 'sd stream compact -d "drop oversized intermediate blobs"'
    }))
  };
}
function resolvePublishBaseTipFs(repoRoot, workspaceDir, headSha, headRef) {
  try {
    const streams = readStreams(workspaceDir);
    const wt = worktreeName(repoRoot);
    const streamName = currentStream(streams, wt);
    const binding = streams.streams[streamName];
    if (binding?.lastPushedTip) {
      const tip = binding.lastPushedTip.trim();
      if (/^[0-9a-f]{40}$/i.test(tip)) {
        return tip.toLowerCase();
      }
    }
    const gitDir = resolveGitDir(repoRoot);
    if (binding?.remoteBranch) {
      const remote = binding.remote ?? "origin";
      const remoteTip = resolveRefDirect(gitDir, `refs/remotes/${remote}/${binding.remoteBranch}`);
      if (remoteTip) {
        return remoteTip.toLowerCase();
      }
    }
    if (headRef?.startsWith("refs/heads/")) {
      const branch = headRef.slice("refs/heads/".length);
      const originTip = resolveRefDirect(gitDir, `refs/remotes/origin/${branch}`);
      if (originTip) {
        return originTip.toLowerCase();
      }
    }
    void headSha;
    return null;
  } catch {
    return null;
  }
}
var PERF_REPORT_RETENTION = 20;
async function checkPerfReports(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "perf-reports", ok: true, detail: "not in a repo; skipped" };
  }
  let perfDir;
  try {
    perfDir = path3.join(repoWorkspaceDir(repoRoot), "perf");
  } catch {
    return { name: "perf-reports", ok: true, detail: "not in a repo; skipped" };
  }
  if (!fs.existsSync(perfDir)) {
    return { name: "perf-reports", ok: true, detail: "no perf reports; skipped" };
  }
  const reports = fs.readdirSync(perfDir).filter((name) => name.endsWith(".json")).sort();
  const total = reports.length;
  if (total <= PERF_REPORT_RETENTION) {
    return {
      name: "perf-reports",
      ok: true,
      detail: `${total} perf report(s) within retention of ${PERF_REPORT_RETENTION}`
    };
  }
  const stale = reports.slice(0, total - PERF_REPORT_RETENTION);
  if (!fix) {
    return {
      name: "perf-reports",
      ok: false,
      detail: `${total} perf reports exceed retention of ${PERF_REPORT_RETENTION}; ${stale.length} prunable`,
      hint: "run `sd doctor fix` to prune old perf reports",
      records: [{
        recordType: "issue",
        name: "perf-reports",
        ok: false,
        path: perfDir,
        detail: `${stale.length} perf report(s) beyond the newest ${PERF_REPORT_RETENTION}`,
        action: "run `sd doctor fix` to prune old perf reports"
      }]
    };
  }
  let removed = 0;
  for (const name of stale) {
    try {
      fs.rmSync(path3.join(perfDir, name), { force: true });
      removed += 1;
    } catch {
    }
  }
  const ok = removed === stale.length;
  const result = {
    name: "perf-reports",
    ok,
    detail: `pruned ${removed} old perf report(s), kept newest ${PERF_REPORT_RETENTION}`,
    records: [{
      recordType: "fix",
      name: "perf-reports",
      ok,
      path: perfDir,
      detail: `pruned ${removed} perf report(s) beyond the newest ${PERF_REPORT_RETENTION}`,
      fixStatus: "pruned"
    }]
  };
  if (!ok) {
    result.hint = "some perf reports could not be removed";
  }
  return result;
}
async function checkRepoMeta(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-meta", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  let meta = readMeta(workspaceDir);
  if (!meta && fix) {
    await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
    meta = readMeta(workspaceDir);
  }
  const issues = [];
  const liveOriginUrl = originUrl(repoRoot);
  const liveFirstCommitSha = firstCommit(repoRoot);
  if (meta?.repoPath !== repoRoot) {
    issues.push({
      name: "repo-meta-path",
      detail: `repo meta repoPath ${JSON.stringify(meta?.repoPath)} does not match current repo root ${JSON.stringify(repoRoot)}`
    });
  }
  if (liveOriginUrl !== null && meta?.originUrl !== liveOriginUrl) {
    issues.push({
      name: "repo-meta-origin-url",
      detail: `repo meta originUrl ${JSON.stringify(meta?.originUrl)} does not match live originUrl ${JSON.stringify(liveOriginUrl)}`
    });
  }
  if (liveFirstCommitSha !== null && meta?.firstCommitSha !== liveFirstCommitSha) {
    issues.push({
      name: "repo-meta-first-commit",
      detail: `repo meta firstCommitSha ${JSON.stringify(meta?.firstCommitSha)} does not match live first commit ${JSON.stringify(liveFirstCommitSha)}`
    });
  }
  if (!fix) {
    if (issues.length === 0) {
      return { name: "repo-meta", ok: true, detail: "repo metadata is healthy" };
    }
    return {
      name: "repo-meta",
      ok: false,
      detail: `${issues.length} repo metadata issue(s)`,
      hint: "run `sd doctor fix` to repair stale repo metadata",
      records: issues.map((issue) => ({
        recordType: "issue",
        name: issue.name,
        ok: false,
        detail: issue.detail,
        action: "run sd doctor fix",
        hint: "run `sd doctor fix` to repair stale repo metadata"
      }))
    };
  }
  if (issues.length === 0) {
    return { name: "repo-meta", ok: true, detail: "repo metadata is healthy" };
  }
  await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
  return {
    name: "repo-meta",
    ok: true,
    detail: `${issues.length} repo metadata issue(s) repaired`,
    records: issues.map((issue) => ({
      recordType: "fix",
      name: issue.name,
      ok: true,
      detail: `repaired ${issue.name} from stale metadata`,
      action: "repaired",
      fixStatus: "repaired"
    }))
  };
}
async function checkWorkspaceFsParity(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "workspace-fs-parity", ok: true, detail: "not in a repo; skipped" };
  }
  let workspaceDir;
  try {
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "workspace-fs-parity", ok: true, detail: "not in a repo; skipped" };
  }
  if (!fs.existsSync(workspaceDir)) {
    return { name: "workspace-fs-parity", ok: true, detail: "no soda workspace yet; skipped" };
  }
  const before = inspectWorkspaceFsParity(repoRoot);
  if (!fix) {
    if (before.ok) {
      return { name: "workspace-fs-parity", ok: true, detail: "workspace exclude and visibility are healthy" };
    }
    return {
      name: "workspace-fs-parity",
      ok: false,
      detail: `workspace filesystem parity degraded: ${before.issues.join("; ")}`,
      hint: "run `sd doctor fix` to restore exclude and Windows Hidden settings",
      records: before.issues.map((issue) => ({
        recordType: "issue",
        name: "workspace-fs-parity",
        ok: false,
        path: workspaceDir,
        detail: issue,
        action: "run `sd doctor fix` to restore exclude and Windows Hidden settings"
      }))
    };
  }
  if (before.ok) {
    return { name: "workspace-fs-parity", ok: true, detail: "workspace exclude and visibility are healthy" };
  }
  const after = ensureWorkspaceFsParity(repoRoot);
  if (after.ok) {
    return {
      name: "workspace-fs-parity",
      ok: true,
      detail: "restored workspace exclude and visibility settings",
      records: [{
        recordType: "fix",
        name: "workspace-fs-parity",
        ok: true,
        path: workspaceDir,
        detail: `repaired: ${before.issues.join("; ")}`,
        fixStatus: "fixed"
      }]
    };
  }
  return {
    name: "workspace-fs-parity",
    ok: false,
    detail: `workspace filesystem parity degraded: ${after.issues.join("; ")}`,
    hint: "re-run `sd doctor fix` after resolving attribute/permission blockers",
    records: after.issues.map((issue) => ({
      recordType: "issue",
      name: "workspace-fs-parity",
      ok: false,
      path: workspaceDir,
      detail: issue,
      action: "re-run `sd doctor fix` after resolving attribute/permission blockers",
      fixStatus: "failed"
    }))
  };
}
async function checkRepoIdentity(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-identity", ok: true, detail: "not in a repo; skipped" };
  }
  let workspaceDir;
  try {
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "repo-identity", ok: true, detail: "not in a repo; skipped" };
  }
  const idFile = path3.join(workspaceDir, "repo-id");
  const present = fs.existsSync(idFile) && fs.readFileSync(idFile, "utf8").trim().length > 0;
  if (present) {
    return { name: "repo-identity", ok: true, detail: "repo identity is initialized" };
  }
  if (fix) {
    await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
    const identity = repoIdentity(repoRoot);
    return {
      name: "repo-identity",
      ok: true,
      detail: `initialized repo identity ${identity}`,
      records: [{ recordType: "fix", name: "repo-identity", ok: true, path: idFile, detail: "minted missing repo identity", fixStatus: "fixed" }]
    };
  }
  if (!fs.existsSync(workspaceDir)) {
    return { name: "repo-identity", ok: true, detail: "no soda workspace yet; nothing to initialize" };
  }
  return {
    name: "repo-identity",
    ok: false,
    detail: "repo identity file .sd/repo-id is missing",
    hint: "run `sd doctor fix` to initialize it",
    records: [{ recordType: "issue", name: "repo-identity", ok: false, path: idFile, detail: "repo identity file .sd/repo-id is missing", action: "run `sd doctor fix` to initialize it" }]
  };
}
async function checkSidequestRoot(globals, fix) {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-root", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const root = resolveSidequestRoot(repoRoot, workspaceDir, void 0, homeDir);
  const audit = await auditSidequestRoot(repoRoot, root, { fix, homeDir });
  if (fix) {
    const ok2 = audit.retained.length === 0;
    const detail = `reclaimed ${audit.removed.length}, retained ${audit.retained.length} stray sidequest dir(s)`;
    const records = sidequestRootRecords(audit, true);
    if (ok2) {
      return { name: "sidequest-root", ok: ok2, detail, records };
    }
    return {
      name: "sidequest-root",
      ok: ok2,
      detail,
      hint: "a retained dir is held open by a live process (a shell cwd inside it or a running executable); it is auto-reclaimed once that process exits",
      records
    };
  }
  const ok = audit.reclaimable.length === 0;
  if (ok) {
    return { name: "sidequest-root", ok, detail: "no reclaimable sidequest dirs" };
  }
  return {
    name: "sidequest-root",
    ok,
    detail: `${audit.reclaimable.length} reclaimable sidequest dir(s)`,
    hint: "run `sd doctor fix` to reclaim them",
    records: sidequestRootRecords(audit, false)
  };
}
function missingWorkspaceOpenedRecords(records, fix) {
  return records.map((record) => ({
    recordType: "issue",
    name: "missing-workspace-opened",
    ok: fix,
    issueKind: "missing-workspace-opened",
    path: record.repoRel,
    detail: `${record.depotPath} in change ${record.clName} is opened for ${record.action} but missing from the workspace`,
    action: fix ? record.heal === "restore-head" ? "restored-from-head" : "removed" : "run sd doctor fix",
    fixStatus: fix ? record.heal === "restore-head" ? "restored" : "removed" : void 0
  }));
}
async function checkMissingWorkspaceOpened(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "missing-workspace-opened", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(workspaceDir)) {
    return { name: "missing-workspace-opened", ok: true, detail: "not a soda workspace; skipped" };
  }
  const wtName = worktreeName(repoRoot);
  const audit = auditMissingWorkspaceOpened(workspaceDir, wtName, repoRoot);
  if (!fix) {
    if (audit.records.length === 0) {
      return { name: "missing-workspace-opened", ok: true, detail: "no missing workspace opened files" };
    }
    return {
      name: "missing-workspace-opened",
      ok: false,
      detail: `${audit.records.length} opened file(s) missing from workspace`,
      hint: "run `sd doctor fix` to drop ghost adds and restore or drop missing edits",
      records: missingWorkspaceOpenedRecords(audit.records, false)
    };
  }
  const repair = await repairMissingWorkspaceOpened(workspaceDir, wtName, repoRoot);
  const fixed = [...repair.dropped, ...repair.restored];
  return {
    name: "missing-workspace-opened",
    ok: repair.retained.length === 0,
    detail: `dropped ${repair.dropped.length}, restored ${repair.restored.length}, retained ${repair.retained.length} missing workspace opened file(s)`,
    hint: repair.retained.length > 0 ? "some missing edits could not be restored from HEAD; restore or revert them manually" : void 0,
    records: missingWorkspaceOpenedRecords(fixed, true)
  };
}
function sidecarOpenedRecords(count, fix) {
  if (count === 0) {
    return [];
  }
  return [{
    recordType: fix ? "fix" : "issue",
    name: "sidecar-opened",
    ok: fix,
    issueKind: "sidecar-opened",
    path: ".sd",
    detail: fix ? `dropped ${count} soda-owned pending record(s) under .sd/` : `${count} soda-owned pending record(s) under .sd/`,
    action: fix ? "removed" : "run sd doctor fix",
    fixStatus: fix ? "removed" : void 0,
    hint: fix ? void 0 : "run `sd doctor fix` to drop soda-owned pending records without deleting workspace files"
  }];
}
async function checkSidecarOpened(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidecar-opened", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(workspaceDir)) {
    return { name: "sidecar-opened", ok: true, detail: "not a soda workspace; skipped" };
  }
  const wtName = worktreeName(repoRoot);
  if (!fix) {
    const audit = auditSidecarOpened(workspaceDir, wtName);
    if (audit.records.length === 0) {
      return { name: "sidecar-opened", ok: true, detail: "no soda-owned pending records" };
    }
    return {
      name: "sidecar-opened",
      ok: false,
      detail: `${audit.records.length} soda-owned pending record(s)`,
      hint: "run `sd doctor fix` to drop soda-owned pending records without deleting workspace files",
      records: sidecarOpenedRecords(audit.records.length, false)
    };
  }
  const repair = await repairSidecarOpened(workspaceDir, wtName);
  if (repair.removed.length === 0) {
    return { name: "sidecar-opened", ok: true, detail: "no soda-owned pending records" };
  }
  return {
    name: "sidecar-opened",
    ok: true,
    detail: `dropped ${repair.removed.length} soda-owned pending record(s)`,
    records: sidecarOpenedRecords(repair.removed.length, true)
  };
}
async function checkStaleOpened(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "stale-opened", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const audit = await auditStaleOpened(workspaceDir, wtName, repoRoot);
  if (!fix) {
    if (audit.safe.length === 0) {
      return { name: "stale-opened", ok: true, detail: "no safe stale opened metadata found" };
    }
    return {
      name: "stale-opened",
      ok: false,
      detail: `${audit.safe.length} safe stale opened record(s)`,
      hint: "run `sd doctor fix` to remove safe stale pending metadata",
      records: staleOpenedRecords(audit.safe, false)
    };
  }
  const repair = await repairStaleOpened(workspaceDir, wtName, repoRoot);
  return {
    name: "stale-opened",
    ok: true,
    detail: `removed ${repair.removed.length} safe stale opened record(s); left ${repair.retained.length} unsafe stale opened record(s) intact`,
    hint: repair.retained.length > 0 ? "unsafe stale opened metadata remains; review it before removing" : void 0,
    records: staleOpenedRecords(repair.removed, true)
  };
}
function phantomDirtyRecords(paths, fix) {
  return paths.map((rel) => ({
    recordType: "issue",
    name: "phantom-dirty",
    ok: fix,
    issueKind: "phantom-dirty",
    path: rel,
    detail: fix ? "restored a working-tree file that git reported modified but is byte-identical to HEAD after filters" : "git reports this path modified but it is byte-identical to HEAD after filters",
    action: fix ? "restored" : "run sd doctor fix",
    fixStatus: fix ? "restored" : void 0
  }));
}
async function checkPhantomDirty(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "phantom-dirty", ok: true, detail: "not in a repo; skipped" };
  }
  if (!fix) {
    const phantoms = phantomDirtyPaths(repoRoot);
    if (phantoms.length === 0) {
      return { name: "phantom-dirty", ok: true, detail: "no phantom-dirty working-tree paths found" };
    }
    return {
      name: "phantom-dirty",
      ok: false,
      detail: `${phantoms.length} phantom-dirty working-tree path(s)`,
      hint: "run `sd doctor fix` to restore them from HEAD",
      records: phantomDirtyRecords(phantoms, false)
    };
  }
  const healed = healPhantomDirtyPaths(repoRoot);
  if (healed.length === 0) {
    return { name: "phantom-dirty", ok: true, detail: "no phantom-dirty working-tree paths found" };
  }
  return {
    name: "phantom-dirty",
    ok: true,
    detail: `restored ${healed.length} phantom-dirty working-tree path(s) from HEAD`,
    records: phantomDirtyRecords(healed, true)
  };
}
async function checkCaseCollision(globals, fix) {
  void fix;
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "case-collision", ok: true, detail: "not in a repo; skipped" };
  }
  const collisions = caseCollidingEntries(repoRoot);
  if (collisions.length === 0) {
    return { name: "case-collision", ok: true, detail: "no case-only path collisions in the index" };
  }
  const records = collisions.map((collision) => {
    const dirtyPath = dirtyCollisionVariant(repoRoot, collision);
    const siblings = collision.variants.map((v) => v.path).join(" and ");
    return {
      recordType: "issue",
      name: "case-collision",
      ok: false,
      issueKind: "case-collision",
      path: dirtyPath,
      detail: `the index tracks case-only siblings ${siblings} that a case-insensitive filesystem cannot both materialize`,
      hint: `resolve with \`sd revert ${dirtyPath} -f\``,
      action: `run \`sd revert ${dirtyPath} -f\``
    };
  });
  return {
    name: "case-collision",
    ok: false,
    detail: `${collisions.length} case-only path collision(s) in the index`,
    hint: "resolve each with `sd revert <path> -f`; soda will not rewrite HEAD automatically",
    records
  };
}
function describeRecoverySidequest(sq) {
  if (sq.issue === "missing-worktree") {
    return `sidequest "${sq.name}" (stream ${sq.stream}) has no worktree at ${sq.path}`;
  }
  return `sidequest "${sq.name}" is missing its stream ref refs/sd/streams/${sq.stream}`;
}
function recommendRecoverySidequest(sq) {
  if (sq.issue === "missing-worktree") {
    return sq.streamTip ? `restore the worktree with \`sd sidequest recover ${sq.name} -t ${sq.streamTip}\`` : `restore the worktree with \`sd sidequest recover ${sq.name} -t <known-good-commit>\``;
  }
  return sq.mergedCommit ? `the merged work is safe at ${sq.mergedCommit}; inspect it with \`sd sidequest inspect ${sq.mergedCommit}\`, then abandon the husk with \`sd sidequest abandon ${sq.name}\`` : `recover the stream with \`sd sidequest recover ${sq.name} -t <known-good-commit>\``;
}
async function checkGitIndex(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "git-index", ok: true, detail: "not in a repo; skipped" };
  }
  let gitDir;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return { name: "git-index", ok: true, detail: "not in a repo; skipped" };
  }
  const indexPath = path3.join(gitDir, "index");
  try {
    fs.statSync(indexPath);
  } catch {
    return { name: "git-index", ok: true, detail: "no git index; skipped" };
  }
  const parsed = readIndexPathBlobs(repoRoot);
  if (parsed) {
    return { name: "git-index", ok: true, detail: "git index is readable" };
  }
  const hint = "run `sd doctor fix` to rebuild the git index from HEAD without changing the worktree";
  const issue = {
    recordType: "issue",
    name: "git-index",
    ok: false,
    issueKind: "git-index-unreadable",
    path: indexPath,
    detail: "the git index is unreadable (DIRC parse failed)",
    hint,
    action: "run sd doctor fix"
  };
  if (!fix) {
    return {
      name: "git-index",
      ok: false,
      detail: "git index is unreadable",
      hint,
      records: [issue]
    };
  }
  try {
    resetIndexToRef(repoRoot, "HEAD");
  } catch (error) {
    const errorMessage = error instanceof Error ? error.message : String(error);
    return {
      name: "git-index",
      ok: false,
      detail: `git index rebuild from HEAD failed: ${errorMessage}`,
      hint,
      records: [{ ...issue, error: errorMessage, action: "rebuild from HEAD failed" }]
    };
  }
  const after = readIndexPathBlobs(repoRoot);
  if (after === null) {
    return {
      name: "git-index",
      ok: false,
      detail: "git index rebuild from HEAD left the index unreadable",
      hint,
      records: [{ ...issue, error: "index still unreadable after rebuild", action: "rebuild from HEAD failed" }]
    };
  }
  return {
    name: "git-index",
    ok: true,
    detail: "rebuilt the git index from HEAD",
    records: [{
      recordType: "fix",
      name: "git-index",
      ok: true,
      issueKind: "git-index-unreadable",
      path: indexPath,
      detail: "rebuilt the git index from HEAD without changing the worktree",
      action: "rebuilt",
      fixStatus: "rebuilt"
    }]
  };
}
function repoRelFromWorkspace(repoRoot, workspacePath) {
  const rel = path3.relative(repoRoot, workspacePath);
  if (rel === "" || rel.startsWith("..") || path3.isAbsolute(rel)) {
    return null;
  }
  return rel.split(path3.sep).join("/");
}
function sodaWorkspaceRel(repoRel) {
  const top = repoRel.split("/")[0] ?? "";
  return top.toLowerCase() === ".sd";
}
function isIgnoredAutoRel(matcher, repoRel) {
  return sodaWorkspaceRel(repoRel) || matcher.isIgnored(repoRel, false);
}
function collectIgnoredAutoOpened(repoRoot, gitDir, workspaceDir, wtName) {
  const matcher = createGitIgnoreMatcher(repoRoot, gitDir);
  const pending = readPending(workspaceDir, wtName);
  const found = [];
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      if (file.auto !== true) {
        continue;
      }
      const repoRel = repoRelFromWorkspace(repoRoot, file.workspacePath);
      if (repoRel === null) {
        continue;
      }
      if (isIgnoredAutoRel(matcher, repoRel)) {
        found.push({ workspacePath: file.workspacePath, repoRel });
      }
    }
  }
  return found;
}
function groupIgnoredOpened(entries) {
  const counts = /* @__PURE__ */ new Map();
  for (const entry of entries) {
    const prefix = entry.repoRel.split("/")[0] ?? entry.repoRel;
    counts.set(prefix, (counts.get(prefix) ?? 0) + 1);
  }
  const prefixes = Array.from(counts.keys());
  prefixes.sort((left, right) => left.localeCompare(right));
  const groups = [];
  for (const prefix of prefixes) {
    groups.push({ repoRel: prefix, count: counts.get(prefix) ?? 0 });
  }
  return groups;
}
function ignoredOpenedRecords(entries, fix) {
  return groupIgnoredOpened(entries).map((group) => ({
    recordType: fix ? "fix" : "issue",
    name: "ignored-opened",
    ok: fix,
    issueKind: "ignored-opened",
    path: group.repoRel,
    detail: fix ? `dropped ${group.count} auto-opened ignored path(s) under ${group.repoRel}/` : `${group.count} auto-opened ignored path(s) under ${group.repoRel}/`,
    action: fix ? "removed" : "run sd doctor fix",
    fixStatus: fix ? "removed" : void 0,
    hint: fix ? void 0 : "run `sd doctor fix` to drop auto-opened ignored paths from pending"
  }));
}
async function checkIgnoredOpened(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "ignored-opened", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(workspaceDir)) {
    return { name: "ignored-opened", ok: true, detail: "not a soda workspace; skipped" };
  }
  let gitDir;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return { name: "ignored-opened", ok: true, detail: "not in a repo; skipped" };
  }
  const wtName = worktreeName(repoRoot);
  const found = collectIgnoredAutoOpened(repoRoot, gitDir, workspaceDir, wtName);
  const hint = "run `sd doctor fix` to drop auto-opened ignored paths from pending";
  if (!fix) {
    if (found.length === 0) {
      return { name: "ignored-opened", ok: true, detail: "no auto-opened ignored paths" };
    }
    return {
      name: "ignored-opened",
      ok: false,
      detail: `${found.length} auto-opened ignored path(s)`,
      hint,
      records: ignoredOpenedRecords(found, false)
    };
  }
  const dropKeys = new Set(found.map((entry) => path3.normalize(entry.workspacePath)));
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    let changed = false;
    for (const changelist of Object.values(state.changelists)) {
      const before = changelist.files.length;
      changelist.files = changelist.files.filter((file) => {
        if (file.auto !== true) {
          return true;
        }
        return !dropKeys.has(path3.normalize(file.workspacePath));
      });
      if (changelist.files.length !== before) {
        changed = true;
      }
    }
    return changed;
  });
  const remaining = collectIgnoredAutoOpened(repoRoot, gitDir, workspaceDir, wtName);
  if (remaining.length > 0) {
    return {
      name: "ignored-opened",
      ok: false,
      detail: `dropped auto-opened ignored paths but ${remaining.length} remain`,
      hint,
      records: ignoredOpenedRecords(remaining, false)
    };
  }
  return {
    name: "ignored-opened",
    ok: true,
    detail: found.length === 0 ? "no auto-opened ignored paths" : `dropped ${found.length} auto-opened ignored path(s)`,
    records: ignoredOpenedRecords(found, true)
  };
}
async function checkGitInterlock(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "git-interlock", ok: true, detail: "not in a repo; skipped" };
  }
  const inspection = inspectGitInterlock(repoRoot);
  if (inspection.healthy) {
    return { name: "git-interlock", ok: true, detail: "git interlock hooks are healthy" };
  }
  if (!fix) {
    let detail = "managed git interlock hooks are missing or stale";
    let hint = "run `sd doctor fix` to recreate the managed git interlock hooks";
    if (inspection.status === "missing-core-hooks-path") {
      detail = "git interlock hooks are not configured; core.hooksPath is unset";
      hint = "run `sd doctor fix` to install the managed git interlock hooks";
    } else if (inspection.status === "developer-disabled") {
      detail = inspection.developerDisabledReason ? `git interlock hooks are disabled by a developer (${inspection.developerDisabledReason})` : "git interlock hooks are disabled by a developer";
      hint = "re-enable the hooks with `sd dev git-interlock enable` or remove the developer-disabled marker before running `sd doctor fix`";
    } else if (inspection.status === "user-owned-hooks-path") {
      detail = `git interlock hooks are not protected: core.hooksPath is set to a user-owned hooksPath (${inspection.configuredHooksPath})`;
      hint = "soda restores core.hooksPath on the next sd command";
    }
    return {
      name: "git-interlock",
      ok: false,
      detail,
      hint,
      records: [{
        recordType: "issue",
        name: "git-interlock",
        ok: false,
        issueKind: inspection.status,
        path: inspection.hooksDir,
        detail: inspection.status === "user-owned-hooks-path" ? `core.hooksPath is set to ${inspection.configuredHooksPath}; hooks are not protected` : inspection.status === "developer-disabled" ? `developer-disabled marker at ${inspection.hooksDir}` : "managed git interlock hooks need repair",
        action: inspection.status === "user-owned-hooks-path" ? "auto-reconcile on next sd command" : "run sd doctor fix",
        hint
      }]
    };
  }
  if (inspection.status === "developer-disabled") {
    return {
      name: "git-interlock",
      ok: false,
      detail: inspection.developerDisabledReason ? `git interlock hooks are disabled by a developer (${inspection.developerDisabledReason})` : "git interlock hooks are disabled by a developer",
      hint: "re-enable the hooks with `sd dev git-interlock enable` or remove the developer-disabled marker before running `sd doctor fix`",
      records: [{
        recordType: "issue",
        name: "git-interlock",
        ok: false,
        issueKind: inspection.status,
        path: inspection.hooksDir,
        detail: `developer-disabled marker at ${inspection.hooksDir}`,
        action: "re-enable with sd dev git-interlock enable",
        hint: "re-enable the hooks with `sd dev git-interlock enable` or remove the developer-disabled marker before running `sd doctor fix`"
      }]
    };
  }
  await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
  const repaired = inspectGitInterlock(repoRoot);
  if (repaired.healthy) {
    return {
      name: "git-interlock",
      ok: true,
      detail: "git interlock hooks restored"
    };
  }
  return {
    name: "git-interlock",
    ok: false,
    detail: `git interlock repair could not be applied: ${repaired.status}`,
    hint: repaired.status === "user-owned-hooks-path" ? "soda restores core.hooksPath on the next sd command" : "manual action required",
    records: [{
      recordType: "issue",
      name: "git-interlock",
      ok: false,
      issueKind: repaired.status,
      path: repaired.hooksDir,
      detail: repaired.status === "user-owned-hooks-path" ? `core.hooksPath is still set to ${repaired.configuredHooksPath}; hooks are not protected` : "managed git interlock hooks could not be repaired",
      action: repaired.status === "user-owned-hooks-path" ? "auto-reconcile on next sd command" : "run sd doctor fix"
    }]
  };
}
async function checkSemanticRecovery(globals, fix) {
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    const ctx = (
      /* SAFETY: asserted as Parameters<typeof scanRecoveryArtifacts>[0]. */
      {
        repoRoot,
        workspaceDir,
        wtName,
        homeDir: (globals.host ?? { homeDir: () => process.env.USERPROFILE ?? process.env.HOME ?? "" }).homeDir()
      }
    );
    const artifacts = scanRecoveryArtifacts(ctx);
    const broken = artifacts.sidequests.filter((sq) => sq.issue !== null && sq.state !== "orphaned");
    const staleCheckouts = artifacts.staleCheckouts;
    const brokenRecords = broken.map((sq) => ({
      recordType: "issue",
      name: "semantic-recovery",
      ok: false,
      issueKind: sq.issue ?? void 0,
      path: sq.path,
      detail: describeRecoverySidequest(sq),
      action: recommendRecoverySidequest(sq)
    }));
    const markerRecords = staleCheckouts.map((marker) => ({
      recordType: fix ? "fix" : "issue",
      name: "semantic-recovery",
      ok: false,
      issueKind: "stale-checkout-marker",
      path: marker.worktree,
      detail: `stale checkout marker from ${marker.from} to ${marker.to} in worktree ${marker.worktree}`,
      action: marker.action
    }));
    if (broken.length === 0 && staleCheckouts.length === 0) {
      return { name: "semantic-recovery", ok: true, detail: "no corrupt sidequest recovery state" };
    }
    if (fix) {
      const repaired = await Promise.all(staleCheckouts.map(async (marker) => {
        if (marker.worktree === wtName && ctx.staleCheckoutRefresh?.refreshed) {
          return {
            ...marker,
            refreshed: true
          };
        }
        const result = await refreshStaleCheckout(workspaceDir, marker.worktree, repoRoot);
        return {
          ...marker,
          refreshed: result.refreshed
        };
      }));
      const records2 = [
        ...brokenRecords,
        ...repaired.map((marker) => ({
          recordType: "fix",
          name: "semantic-recovery",
          ok: marker.refreshed,
          issueKind: "stale-checkout-marker",
          path: marker.worktree,
          detail: marker.refreshed ? `repaired stale checkout marker from ${marker.from} to ${marker.to} in worktree ${marker.worktree}` : `stale checkout marker from ${marker.from} to ${marker.to} in worktree ${marker.worktree} could not be repaired`,
          action: marker.refreshed ? "repaired stale checkout marker" : "manual action required",
          fixStatus: marker.refreshed ? "repaired" : "failed"
        }))
      ];
      return {
        name: "semantic-recovery",
        ok: broken.length === 0 && repaired.every((marker) => marker.refreshed),
        detail: broken.length === 0 ? repaired.length > 0 ? `${repaired.length} stale checkout marker(s) repaired` : "no corrupt sidequest recovery state" : `${broken.length} corrupt sidequest(s) need recovery`,
        records: records2
      };
    }
    const records = [...brokenRecords, ...markerRecords];
    return {
      name: "semantic-recovery",
      ok: false,
      detail: `${broken.length} corrupt sidequest(s) need recovery${staleCheckouts.length > 0 ? `; ${staleCheckouts.length} stale checkout marker(s) need repair` : ""}`,
      records
    };
  } catch (err) {
    return { name: "semantic-recovery", ok: false, detail: `semantic recovery scan failed: ${/* SAFETY: asserted as Error. */
    err.message}` };
  }
}
function normalizeBranchRef(ref) {
  if (!ref) {
    return null;
  }
  const trimmed = ref.trim();
  if (!trimmed) {
    return null;
  }
  if (trimmed.startsWith("refs/heads/")) {
    return trimmed.slice("refs/heads/".length);
  }
  if (trimmed.startsWith("refs/remotes/")) {
    const rest = trimmed.slice("refs/remotes/".length);
    const slashIndex = rest.indexOf("/");
    return slashIndex >= 0 ? rest.slice(slashIndex + 1) : rest;
  }
  return trimmed;
}
function createStreamEntry(name) {
  return {
    name,
    createdAt: (/* @__PURE__ */ new Date(0)).toISOString(),
    remote: void 0,
    remoteBranch: void 0,
    lastPushedTip: void 0
  };
}
function writeStreamsFile(filePath, state) {
  fs.mkdirSync(path3.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, `${JSON.stringify(state, null, 2)}
`, "utf8");
  fs.renameSync(tmp, filePath);
}
async function repairStreamIdentityDrift(workspaceDir, wtName, resolution) {
  const currentStreamName = resolution.currentStreamName;
  const schemaInfo = inspectStreamsFile(workspaceDir);
  const hadLegacySchema = schemaInfo.legacySchemaVersion !== null;
  const initialState = readStreams(workspaceDir, { ensureDefaultStream: true, wtName, migrate: true });
  const beforeCurrentPointer = initialState.current[wtName];
  const beforeDefaultStreamEntry = initialState.streams[DEFAULT_STREAM];
  const beforeCurrentStreamEntry = initialState.streams[currentStreamName];
  const state = repairStreamsState(initialState, {
    wtName,
    ensureDefaultStream: true,
    repairCurrent: true
  });
  let changed = hadLegacySchema;
  if (state.current[wtName] !== beforeCurrentPointer) {
    changed = true;
  }
  if (state.streams[DEFAULT_STREAM] !== beforeDefaultStreamEntry) {
    changed = true;
  }
  if (state.streams[currentStreamName] !== beforeCurrentStreamEntry) {
    changed = true;
  }
  const parsedStreams = schemaInfo.parsed && isObjectOrNull(schemaInfo.parsed.streams) && schemaInfo.parsed.streams !== null && !Array.isArray(schemaInfo.parsed.streams) ? schemaInfo.parsed.streams : null;
  if (state.streams[DEFAULT_STREAM] && (!parsedStreams || parsedStreams[DEFAULT_STREAM] === void 0)) {
    changed = true;
  }
  if (state.streams[currentStreamName] && (!parsedStreams || parsedStreams[currentStreamName] === void 0)) {
    changed = true;
  }
  if (!state.streams[DEFAULT_STREAM]) {
    state.streams[DEFAULT_STREAM] = /* SAFETY: asserted as never. */
    createStreamEntry(DEFAULT_STREAM);
    changed = true;
  }
  if (!state.streams[currentStreamName]) {
    state.streams[currentStreamName] = /* SAFETY: asserted as never. */
    createStreamEntry(currentStreamName);
    changed = true;
  }
  const attachedBranch = normalizeBranchRef(resolution.attachedBranchRef);
  if (currentStreamName !== DEFAULT_STREAM && attachedBranch) {
    state.current[wtName] = DEFAULT_STREAM;
    if (!state.streams[DEFAULT_STREAM]) {
      state.streams[DEFAULT_STREAM] = /* SAFETY: asserted as never. */
      createStreamEntry(DEFAULT_STREAM);
    }
    const reboundDefaultBranch = normalizeBranchRef(state.defaultBranch);
    if (!reboundDefaultBranch || reboundDefaultBranch !== attachedBranch) {
      state.defaultBranch = attachedBranch;
    }
    changed = true;
  }
  if (currentStreamName === DEFAULT_STREAM) {
    const currentDefaultBranch = normalizeBranchRef(state.defaultBranch);
    if (attachedBranch) {
      if (!currentDefaultBranch || currentDefaultBranch !== attachedBranch) {
        state.defaultBranch = attachedBranch;
        changed = true;
      }
    } else if (currentDefaultBranch) {
      state.defaultBranch = void 0;
      changed = true;
    }
  }
  if (!changed) {
    return false;
  }
  writeStreamsFile(path3.join(workspaceDir, "streams.json"), state);
  return true;
}
async function runStreamDiagnostics(globals, fix) {
  let repoRoot;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return [{ name: "streams", ok: true, detail: "not in a repo; skipped" }];
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  let schemaInfo = inspectStreamsFile(workspaceDir);
  if (schemaInfo.parsed === null) {
    return [];
  }
  let diagnostics = [];
  if (fix || schemaInfo.legacySchemaVersion === null) {
    let resolution = resolveStreamIdentity(repoRoot, workspaceDir, wtName, { migrate: fix });
    if (fix) {
      await repairStreamIdentityDrift(workspaceDir, wtName, resolution);
      resolution = resolveStreamIdentity(repoRoot, workspaceDir, wtName, { migrate: true, ensureDefaultStream: true });
      schemaInfo = inspectStreamsFile(workspaceDir);
    }
    diagnostics = resolution.diagnostics;
  }
  const records = [];
  records.push({
    name: "streams-schema",
    ok: schemaInfo.legacySchemaVersion === null,
    detail: schemaInfo.legacySchemaVersion === null ? "workspace streams.json schema is current" : `workspace streams.json uses legacy schema version ${schemaInfo.legacySchemaVersion}`,
    hint: schemaInfo.legacySchemaVersion === null ? void 0 : "run `sd doctor fix` to migrate the stream store"
  });
  const checkKinds = [
    { kind: "missing-current-pointer", name: "streams-current-pointer" },
    { kind: "missing-stream-entry", name: "streams-stream-entry" },
    { kind: "missing-default-binding", name: "streams-default-binding" },
    { kind: "branch-upstream-mismatch", name: "streams-branch-mismatch" },
    { kind: "detached-head", name: "streams-detached-head" },
    { kind: "named-stream-attached-head", name: "streams-named-attached-head" }
  ];
  for (const checkKind of checkKinds) {
    const diagnostic = diagnostics.find((entry) => entry.kind === checkKind.kind);
    records.push({
      name: checkKind.name,
      ok: !diagnostic,
      detail: diagnostic ? diagnostic.message : `no ${checkKind.kind.replace(/-/g, " ")} issue detected`,
      hint: diagnostic ? fix ? void 0 : "run `sd doctor fix` to repair the stream binding" : void 0
    });
  }
  return records;
}
async function doctorCommand(opts, globals) {
  const io = globals.host ?? productionHost;
  const fix = opts.fix === true;
  void fix;
  const capture = null;
  const renderer = createProgressRenderer({
    err: {
      write: (chunk) => {
        io.err(chunk);
        return true;
      }
    },
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns
  });
  const onProgress = (update) => {
    renderer.emit({
      command: "doctor",
      phase: update.phase,
      message: update.phase === "scan" ? "scanning undo residue" : "reclaiming undo residue",
      current: update.current,
      total: update.total
    });
  };
  let results;
  try {
    results = opts.only?.length ? await runChecks(globals, fix, onProgress, opts.only) : [...await runStreamDiagnostics(globals, fix), ...await runChecks(globals, fix, onProgress)];
  } finally {
    renderer.done();
  }
  const rs = new ResultSet("doctor");
  let allOk = true;
  for (const r of results) {
    const records = r.records ?? (r.ok ? [] : [{
      recordType: "issue",
      name: r.name,
      ok: r.ok,
      detail: r.detail,
      hint: r.hint,
      action: r.hint ?? "inspect and repair manually"
    }]);
    for (const record of records) {
      allOk = allOk && record.ok;
      const fields = [
        ...record.recordType ? [{ tag: "recordType", value: record.recordType }] : [],
        { tag: "name", value: record.name },
        { tag: "ok", value: record.ok },
        ...record.issueKind ? [{ tag: "issueKind", value: record.issueKind }] : [],
        ...record.path ? [{ tag: "path", value: record.path }] : [],
        { tag: "detail", value: record.detail },
        ...record.action ? [{ tag: "action", value: record.action }] : [],
        ...record.fixStatus ? [{ tag: "fixStatus", value: record.fixStatus }] : [],
        ...record.error ? [{ tag: "error", value: record.error }] : [],
        ...record.orphanDirs !== void 0 ? [{ tag: "orphanDirs", value: record.orphanDirs }] : [],
        ...record.pendingOrphanDirs !== void 0 ? [{ tag: "pendingOrphanDirs", value: record.pendingOrphanDirs }] : [],
        ...record.staleTempFiles !== void 0 ? [{ tag: "staleTempFiles", value: record.staleTempFiles }] : [],
        ...record.pendingTempFiles !== void 0 ? [{ tag: "pendingTempFiles", value: record.pendingTempFiles }] : [],
        ...record.reclaimedBytes !== void 0 ? [{ tag: "reclaimedBytes", value: record.reclaimedBytes }] : []
      ];
      if (record.hint) {
        fields.push({ tag: "hint", value: record.hint });
      }
      rs.addRecord(fields);
    }
  }
  const out = formatResult(rs);
  io.out(out);
  const exitCode = allOk ? 0 : 1;
  writeJournalEnd(capture, { status: allOk ? "ok" : "error", exitCode, outputPreview: out });
  io.setExitCode(exitCode);
}
export {
  doctorCommand,
  runChecks
};
