import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  atomicWriteFileSync
} from "./chunk-IPXSZ7BA.js";
import {
  reviewSessionDir,
  reviewSessionsRoot
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/review/sessionStore.ts
import path from "node:path";
var REVIEW_SESSION_SCHEMA_VERSION = 1;
function reviewSessionsRoot2(workspaceDir) {
  return reviewSessionsRoot(workspaceDir);
}
function reviewSessionDir2(workspaceDir, sessionId) {
  return reviewSessionDir(workspaceDir, sanitizeSessionId(sessionId));
}
function createReviewSession(input) {
  const sessionId = sanitizeSessionId(input.sessionId);
  if (!sessionId) {
    throw new Error("review session id is required");
  }
  const now = (input.now ?? (() => /* @__PURE__ */ new Date()))().toISOString();
  const dir = reviewSessionDir2(input.workspaceDir, sessionId);
  fs.mkdirSync(path.join(dir, "runtime"), { recursive: true });
  fs.mkdirSync(path.join(dir, "logs"), { recursive: true });
  const manifest = {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId,
    surface: input.surface,
    status: "running",
    createdAt: now,
    updatedAt: now,
    repoRoot: input.repoRoot,
    cwd: input.cwd,
    openTaskCount: input.openTaskCount ?? 0,
    rev: 0
  };
  if (input.title !== void 0) {
    manifest.title = input.title;
  }
  writeManifest(dir, manifest);
  const journalPath = path.join(dir, "journal.ndjson");
  if (!fs.existsSync(journalPath)) {
    atomicWriteFileSync(journalPath, "");
  }
  return { sessionId, dir };
}
function updateReviewSessionRuntime(input) {
  const dir = requireSessionDir(input.workspaceDir, input.sessionId);
  const manifest = readManifestFile(path.join(dir, "manifest.json"));
  const now = (input.now ?? (() => /* @__PURE__ */ new Date()))().toISOString();
  const capabilities = input.runtime.capabilities?.filter(
    (value) => isRuntimeString(value) && value.length > 0
  );
  const runtime = {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    kind: input.runtime.kind,
    pid: input.runtime.pid,
    startedAt: input.runtime.startedAt,
    heartbeatAt: input.runtime.heartbeatAt
  };
  if (input.runtime.url !== void 0) {
    runtime.url = input.runtime.url;
  }
  if (capabilities && capabilities.length > 0) {
    runtime.capabilities = capabilities;
  }
  atomicWriteFileSync(runtimePath(dir), `${JSON.stringify(runtime)}
`);
  writeManifest(dir, {
    ...manifest,
    status: "running",
    updatedAt: now,
    rev: manifest.rev + 1
  });
}
function clearReviewSessionRuntime(workspaceDir, sessionId) {
  const dir = reviewSessionDir2(workspaceDir, sessionId);
  const target = runtimePath(dir);
  if (fs.existsSync(target)) {
    fs.rmSync(target, { force: true });
  }
}
function writeReviewSessionStructure(workspaceDir, sessionId, structure) {
  const dir = requireSessionDir(workspaceDir, sessionId);
  if (structure.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review structure schemaVersion: ${String(structure.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`
    );
  }
  atomicWriteFileSync(structurePath(dir), `${JSON.stringify(structure)}
`);
}
function readReviewSessionStructure(workspaceDir, sessionId) {
  const dir = reviewSessionDir2(workspaceDir, sessionId);
  const filePath = structurePath(dir);
  if (!fs.existsSync(filePath)) {
    return null;
  }
  const raw = (
    /* SAFETY: asserted as Partial<ReviewSessionStructure>. */
    JSON.parse(fs.readFileSync(filePath, "utf8"))
  );
  if (raw.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review structure schemaVersion: ${String(raw.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`
    );
  }
  if (!isRuntimeString(raw.sessionId) || !raw.sessionId) {
    throw new Error("review structure missing sessionId");
  }
  if (!Array.isArray(raw.files)) {
    throw new Error("review structure missing files array");
  }
  return {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: raw.sessionId,
    generatedAt: String(raw.generatedAt ?? ""),
    files: raw.files.map((file) => ({
      id: String(file.id ?? ""),
      path: String(file.path ?? ""),
      cl: String(file.cl ?? "default"),
      action: String(file.action ?? ""),
      additions: isRuntimeNumber(file.additions) ? file.additions : null,
      deletions: isRuntimeNumber(file.deletions) ? file.deletions : null
    }))
  };
}
function readReviewSession(workspaceDir, sessionId, isProcessAlive = defaultIsProcessAlive) {
  const dir = reviewSessionDir2(workspaceDir, sessionId);
  const manifestPath = path.join(dir, "manifest.json");
  if (!fs.existsSync(manifestPath)) {
    return null;
  }
  const manifest = readManifestFile(manifestPath);
  const runtime = readRuntimeFile(runtimePath(dir));
  const alive = runtime !== null && isProcessAlive(runtime.pid);
  return {
    dir,
    sessionId: manifest.sessionId,
    manifest,
    runtime,
    alive
  };
}
function listReviewSessions(input) {
  const root = reviewSessionsRoot2(input.workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  const isAlive = input.isProcessAlive ?? defaultIsProcessAlive;
  const out = [];
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) {
      continue;
    }
    try {
      const snap = readReviewSession(input.workspaceDir, entry.name, isAlive);
      if (snap) {
        out.push(snap);
      }
    } catch {
    }
  }
  out.sort((a, b) => a.sessionId.localeCompare(b.sessionId));
  return out;
}
function scanReviewSessionsForReclaim(input) {
  const root = reviewSessionsRoot2(input.workspaceDir);
  const items = [];
  if (!fs.existsSync(root)) {
    return { items, liveCount: 0, deadCount: 0, malformedCount: 0 };
  }
  const isAlive = input.isProcessAlive ?? defaultIsProcessAlive;
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) {
      continue;
    }
    const dir = path.join(root, entry.name);
    try {
      const snap = readReviewSession(input.workspaceDir, entry.name, isAlive);
      if (!snap) {
        items.push({
          sessionId: entry.name,
          path: dir,
          action: "remove-malformed",
          detail: "session directory is missing a readable manifest"
        });
        continue;
      }
      if (snap.alive) {
        items.push({
          sessionId: snap.sessionId,
          path: dir,
          action: "keep-live",
          detail: `runtime pid ${snap.runtime?.pid ?? "?"} is alive`,
          openTaskCount: snap.manifest.openTaskCount,
          alive: true
        });
        continue;
      }
      items.push({
        sessionId: snap.sessionId,
        path: dir,
        action: "dispose-dead",
        detail: snap.runtime ? `runtime pid ${snap.runtime.pid} is dead` : snap.manifest.openTaskCount > 0 ? `orphaned session with ${snap.manifest.openTaskCount} open thread(s)` : "no live runtime",
        openTaskCount: snap.manifest.openTaskCount,
        alive: false
      });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      items.push({
        sessionId: entry.name,
        path: dir,
        action: "remove-malformed",
        detail: message
      });
    }
  }
  items.sort((a, b) => a.sessionId.localeCompare(b.sessionId));
  return {
    items,
    liveCount: items.filter((item) => item.action === "keep-live").length,
    deadCount: items.filter((item) => item.action === "dispose-dead").length,
    malformedCount: items.filter((item) => item.action === "remove-malformed").length
  };
}
function reclaimReviewSessions(input) {
  const scan = scanReviewSessionsForReclaim(input);
  const removed = [];
  const failed = [];
  if (!input.fix) {
    return { ...scan, removed, failed };
  }
  for (const item of scan.items) {
    if (item.action === "keep-live") {
      continue;
    }
    try {
      if (item.action === "remove-malformed") {
        fs.rmSync(item.path, { recursive: true, force: true });
        removed.push(item.sessionId);
        continue;
      }
      const outcome = disposeReviewSession({
        workspaceDir: input.workspaceDir,
        sessionId: item.sessionId,
        now: input.now
      });
      if (outcome.outcome === "deleted" || outcome.outcome === "missing") {
        removed.push(item.sessionId);
      }
    } catch {
      failed.push(item.sessionId);
    }
  }
  return { ...scan, removed, failed };
}
function disposeReviewSession(input) {
  const dir = reviewSessionDir2(input.workspaceDir, input.sessionId);
  const manifestPath = path.join(dir, "manifest.json");
  if (!fs.existsSync(manifestPath)) {
    return { outcome: "missing", sessionId: input.sessionId };
  }
  const manifest = readManifestFile(manifestPath);
  clearReviewSessionRuntime(input.workspaceDir, input.sessionId);
  fs.rmSync(dir, { recursive: true, force: true });
  return { outcome: "deleted", sessionId: manifest.sessionId };
}
function defaultIsProcessAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    const code = (
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      error.code
    );
    if (code === "EPERM") {
      return true;
    }
    return false;
  }
}
function requireSessionDir(workspaceDir, sessionId) {
  const dir = reviewSessionDir2(workspaceDir, sessionId);
  if (!fs.existsSync(path.join(dir, "manifest.json"))) {
    throw new Error(`review session not found: ${sessionId}`);
  }
  return dir;
}
function runtimePath(sessionDir) {
  return path.join(sessionDir, "runtime", "process.json");
}
function structurePath(sessionDir) {
  return path.join(sessionDir, "structure.json");
}
function writeManifest(sessionDir, manifest) {
  atomicWriteFileSync(path.join(sessionDir, "manifest.json"), `${JSON.stringify(manifest)}
`);
}
function readManifestFile(filePath) {
  const raw = (
    /* SAFETY: asserted as Partial<ReviewSessionManifest>. */
    JSON.parse(fs.readFileSync(filePath, "utf8"))
  );
  if (raw.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review session schemaVersion: ${String(raw.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`
    );
  }
  if (!isRuntimeString(raw.sessionId) || !raw.sessionId) {
    throw new Error("review session manifest missing sessionId");
  }
  if (raw.surface !== "vdiff" && raw.surface !== "tdiff") {
    throw new Error(`review session manifest has invalid surface: ${String(raw.surface)}`);
  }
  if (raw.status !== "running" && raw.status !== "suspended" && raw.status !== "closed") {
    throw new Error(`review session manifest has invalid status: ${String(raw.status)}`);
  }
  const manifest = {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: raw.sessionId,
    surface: raw.surface,
    status: raw.status,
    createdAt: String(raw.createdAt ?? ""),
    updatedAt: String(raw.updatedAt ?? ""),
    repoRoot: String(raw.repoRoot ?? ""),
    cwd: String(raw.cwd ?? ""),
    openTaskCount: Number(raw.openTaskCount ?? 0),
    rev: Number(raw.rev ?? 0)
  };
  if (isRuntimeString(raw.title)) {
    manifest.title = raw.title;
  }
  return manifest;
}
function readRuntimeFile(filePath) {
  if (!fs.existsSync(filePath)) {
    return null;
  }
  const raw = (
    /* SAFETY: asserted as Partial<ReviewSessionRuntime>. */
    JSON.parse(fs.readFileSync(filePath, "utf8"))
  );
  if (raw.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review session runtime schemaVersion: ${String(raw.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`
    );
  }
  if (raw.kind !== "vdiff-worker" && raw.kind !== "tdiff-process") {
    throw new Error(`review session runtime has invalid kind: ${String(raw.kind)}`);
  }
  if (!Number.isInteger(raw.pid)) {
    throw new Error("review session runtime missing pid");
  }
  const capabilities = Array.isArray(raw.capabilities) ? raw.capabilities.filter((value) => isRuntimeString(value) && value.length > 0) : void 0;
  const runtime = {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    kind: raw.kind,
    pid: (
      /* SAFETY: asserted as number after Number.isInteger validation. */
      raw.pid
    ),
    startedAt: String(raw.startedAt ?? ""),
    heartbeatAt: String(raw.heartbeatAt ?? "")
  };
  if (isRuntimeString(raw.url)) {
    runtime.url = raw.url;
  }
  if (capabilities && capabilities.length > 0) {
    runtime.capabilities = capabilities;
  }
  return runtime;
}
function sanitizeSessionId(sessionId) {
  return sessionId.trim().replace(/[^a-zA-Z0-9._-]+/g, "-");
}

export {
  REVIEW_SESSION_SCHEMA_VERSION,
  reviewSessionDir2 as reviewSessionDir,
  createReviewSession,
  updateReviewSessionRuntime,
  writeReviewSessionStructure,
  readReviewSessionStructure,
  readReviewSession,
  listReviewSessions,
  reclaimReviewSessions,
  disposeReviewSession
};
