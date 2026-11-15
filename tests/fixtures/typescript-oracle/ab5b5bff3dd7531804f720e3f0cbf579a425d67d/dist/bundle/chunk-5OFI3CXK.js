import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  notInRepo
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/git/head.ts
import path5 from "node:path";

// src/platform/proc.ts
import { spawnSync, spawn } from "node:child_process";
import os from "node:os";
import path4 from "node:path";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";

// src/git/interlockMeta.ts
import path2 from "node:path";
import crypto2 from "node:crypto";

// src/workspace/paths.ts
import path from "node:path";
import crypto from "node:crypto";
function findRepoRoot(start) {
  let dir = path.resolve(start);
  for (; ; ) {
    if (fs.existsSync(path.join(dir, ".git"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) {
      throw notInRepo(start);
    }
    dir = parent;
  }
}
function repoWorkspaceDir(repoRoot) {
  const commonGitDir = mainGitDir(repoRoot);
  return path.join(path.dirname(commonGitDir), ".sd");
}
function metaPath(workspaceDir) {
  return path.join(workspaceDir, "meta.json");
}
function isWorkspaceInitialized(repoRoot) {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(metaPath(workspaceDir))) {
    return false;
  }
  try {
    return fs.readFileSync(path.join(workspaceDir, "repo-id"), "utf8").trim().length > 0;
  } catch {
    return false;
  }
}
function counterPath(workspaceDir) {
  return path.join(workspaceDir, "cl-counter");
}
function streamsPath(workspaceDir) {
  return path.join(workspaceDir, "streams.json");
}
function gitInterlockHooksDir(workspaceDir) {
  return path.join(workspaceDir, "git-hooks");
}
function gitInterlockMetaPath(workspaceDir) {
  return path.join(workspaceDir, "git-hooks-meta.json");
}
function worktreesRoot(workspaceDir) {
  return path.join(workspaceDir, "worktrees");
}
function shelvesRoot(workspaceDir) {
  return path.join(workspaceDir, "shelves");
}
function reviewSessionsRoot(workspaceDir) {
  return path.join(workspaceDir, "review", "sessions");
}
function reviewSessionDir(workspaceDir, sessionId) {
  return path.join(reviewSessionsRoot(workspaceDir), sessionId);
}
function worktreeDir(workspaceDir, wtName) {
  return path.join(worktreesRoot(workspaceDir), wtName);
}
function pendingPath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "pending.json");
}
function statePath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "state.json");
}
function conflictsPath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "conflicts.json");
}
function mergeTransactionPath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "merge-transaction.json");
}
function unsubmitTransactionPath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "unsubmit-transaction.json");
}
function resolutionCachePath(workspaceDir) {
  return path.join(workspaceDir, "resolution-cache.json");
}
function carryJournalPath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "carry-journal.json");
}
function carryGuardDir(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "carry-guard");
}
function unsubmitGuardDir(workspaceDir) {
  return path.join(workspaceDir, "unsubmit-guard");
}
function submitAtomicDir(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "submit-atomic");
}
function scratchIndexPath(workspaceDir, wtName) {
  return path.join(worktreeDir(workspaceDir, wtName), "scratch.idx");
}
function clonePrefixFor(firstCommitSha, repoRoot) {
  if (firstCommitSha && firstCommitSha.length >= 4) {
    return firstCommitSha.substring(0, 4);
  }
  return crypto.createHash("sha1").update(repoRoot, "utf8").digest("hex").substring(0, 4);
}
function ensureDir(dir) {
  fs.mkdirSync(dir, { recursive: true });
}
function ensureRepoLayout(workspaceDir, wtName) {
  ensureDir(worktreeDir(workspaceDir, wtName));
  ensureDir(shelvesRoot(workspaceDir));
}
function ensureSdExcluded(repoRoot) {
  const infoDir = path.join(mainGitDir(repoRoot), "info");
  const excludePath = path.join(infoDir, "exclude");
  const line = "/.sd/";
  let body = "";
  try {
    body = fs.readFileSync(excludePath, "utf8");
  } catch {
  }
  const has = body.split(/\r?\n/).some((l) => l.trim() === line);
  if (has) {
    return;
  }
  ensureDir(infoDir);
  const sep = body.length === 0 || body.endsWith("\n") ? "" : "\n";
  fs.appendFileSync(excludePath, `${sep}${line}
`, "utf8");
}

// src/git/interlockMeta.ts
function toDurableMeta(record, currentConfig) {
  return {
    version: 1,
    priorHooksPath: record.priorHooksPath,
    resolvedHooksPath: record.resolvedHooksPath,
    scope: record.scope,
    generation: record.generation,
    capturedAt: record.capturedAt,
    restorationToken: record.restorationToken,
    currentConfig
  };
}
function fromDurableMeta(meta) {
  return {
    priorHooksPath: meta.priorHooksPath,
    resolvedHooksPath: meta.resolvedHooksPath,
    scope: meta.scope,
    generation: meta.generation,
    capturedAt: meta.capturedAt,
    restorationToken: meta.restorationToken
  };
}
function isRecord(value) {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}
function assertValidDurableMeta(meta, pathHint) {
  if (!isRecord(meta)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: payload is not an object`);
  }
  const value = meta;
  if (value.version !== 1) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: unsupported version ${String(value.version)}`);
  }
  const priorHooksPath = value.priorHooksPath;
  if (!isRuntimeString(priorHooksPath)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: priorHooksPath is invalid`);
  }
  const resolvedHooksPath = value.resolvedHooksPath;
  if (!isRuntimeString(resolvedHooksPath)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: resolvedHooksPath is invalid`);
  }
  const scope = value.scope;
  if (!isRuntimeString(scope)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: scope is invalid`);
  }
  const generation = value.generation;
  if (!isRuntimeNumber(generation) || !Number.isInteger(generation)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: generation is invalid`);
  }
  const capturedAt = value.capturedAt;
  if (!isRuntimeString(capturedAt)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: capturedAt is invalid`);
  }
  const restorationToken = value.restorationToken;
  if (!isRuntimeString(restorationToken)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: restorationToken is invalid`);
  }
  const currentConfig = value.currentConfig;
  if (!isRuntimeString(currentConfig)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: currentConfig is invalid`);
  }
  return {
    version: 1,
    priorHooksPath,
    resolvedHooksPath,
    scope,
    generation,
    capturedAt,
    restorationToken,
    currentConfig
  };
}
function readInterlockMetaFile(workspaceDir) {
  const metaPath2 = gitInterlockMetaPath(workspaceDir);
  if (!fs.existsSync(metaPath2)) {
    return null;
  }
  let text;
  try {
    text = fs.readFileSync(metaPath2, "utf8");
  } catch (err) {
    throw new Error(`could not read git interlock metadata at ${metaPath2}: ${/* SAFETY: asserted as Error. */
    err.message}`);
  }
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new Error(`malformed git interlock metadata at ${metaPath2}: ${/* SAFETY: asserted as Error. */
    err.message}`);
  }
  return assertValidDurableMeta(parsed, metaPath2);
}
function writeInterlockMeta(workspaceDir, record, currentConfig) {
  const metaPath2 = gitInterlockMetaPath(workspaceDir);
  ensureDir(path2.dirname(metaPath2));
  const payload = toDurableMeta(record, currentConfig);
  const text = `${JSON.stringify(payload, null, 2)}
`;
  fs.writeFileSync(metaPath2, text, "utf8");
}
function readInterlockMeta(workspaceDir) {
  const meta = readInterlockMetaFile(workspaceDir);
  if (!meta) {
    return null;
  }
  return fromDurableMeta(meta);
}
function computeRestorationToken(record, currentConfig) {
  const payload = [
    record.priorHooksPath,
    record.resolvedHooksPath,
    record.scope,
    String(record.generation),
    record.capturedAt,
    currentConfig ?? ""
  ].join("\0");
  return crypto2.createHash("sha256").update(payload, "utf8").digest("hex");
}
function buildGitInterlockProvenanceRecord(args) {
  const resolvedHooksPath = path2.resolve(args.repoRoot, args.priorHooksPath);
  const record = {
    priorHooksPath: args.priorHooksPath,
    resolvedHooksPath,
    scope: args.scope,
    generation: args.generation,
    capturedAt: args.capturedAt,
    restorationToken: args.restorationToken ?? ""
  };
  return {
    ...record,
    restorationToken: record.restorationToken || computeRestorationToken(record, args.currentConfig)
  };
}
function matchesRecordedGeneration(record, currentConfig) {
  if ("currentConfig" in record) {
    return record.currentConfig === currentConfig;
  }
  return computeRestorationToken(record, currentConfig) === record.restorationToken;
}
function recordGitInterlockProvenance(args) {
  const record = buildGitInterlockProvenanceRecord({
    repoRoot: args.repoRoot,
    priorHooksPath: args.priorHooksPath,
    scope: args.scope,
    generation: args.generation,
    capturedAt: args.capturedAt,
    currentConfig: args.currentConfig,
    restorationToken: args.restorationToken
  });
  writeInterlockMeta(args.workspaceDir, record, args.currentConfig);
  return record;
}
function readGitInterlockProvenance(args) {
  return readInterlockMeta(args.workspaceDir);
}
function compareAndSwapGitInterlockProvenance(args) {
  const meta = readInterlockMetaFile(args.workspaceDir);
  if (!meta) {
    return false;
  }
  if (!matchesRecordedGeneration(meta, args.currentConfig)) {
    return false;
  }
  writeInterlockMeta(args.workspaceDir, args.replacement, args.currentConfig);
  return true;
}

// src/platform/perf.ts
import path3 from "node:path";
import { AsyncLocalStorage } from "node:async_hooks";
var perfStore = new AsyncLocalStorage();
var activePerfScopes = 0;
function createPerfSink(options = {}) {
  if (!options.enabled) {
    return void 0;
  }
  return new PerfRecorderImpl(options.reportPath);
}
function runWithPerf(recorder, fn) {
  const scope = { recorder, active: true };
  activePerfScopes += 1;
  const leaveScope = () => {
    scope.active = false;
    activePerfScopes -= 1;
  };
  try {
    const result = perfStore.run(scope, fn);
    if (result instanceof Promise) {
      return result.then(
        (value) => {
          leaveScope();
          return value;
        },
        (error) => {
          leaveScope();
          throw error;
        }
      );
    }
    leaveScope();
    return result;
  } catch (error) {
    leaveScope();
    throw error;
  }
}
function getActivePerf() {
  if (activePerfScopes === 0) {
    return void 0;
  }
  const scope = perfStore.getStore();
  return scope?.active ? scope.recorder : void 0;
}
var PerfRecorderImpl = class {
  phases = [];
  events = [];
  activeSpans = [];
  reportPath;
  constructor(reportPath) {
    this.reportPath = reportPath;
  }
  startSpan(name, payload) {
    const phase = {
      name,
      startMs: Date.now(),
      endMs: Date.now(),
      durationMs: 0,
      payload: normalizePayload(payload)
    };
    this.phases.push(phase);
    this.activeSpans.push({ name, phase });
  }
  endSpan(name, payload) {
    for (let i = this.activeSpans.length - 1; i >= 0; i -= 1) {
      const active = this.activeSpans[i];
      if (active.name !== name) {
        continue;
      }
      const endMs2 = Date.now();
      active.phase.endMs = endMs2;
      active.phase.durationMs = Math.max(0, endMs2 - active.phase.startMs);
      active.phase.payload = mergePayload(active.phase.payload, payload);
      this.activeSpans.splice(i, 1);
      return;
    }
    const endMs = Date.now();
    this.phases.push({
      name,
      startMs: endMs,
      endMs,
      durationMs: 0,
      payload: normalizePayload(payload)
    });
  }
  recordEvent(name, payload) {
    const existing = this.events.find((event) => event.name === name);
    if (existing) {
      existing.payload = mergePayload(existing.payload, payload);
      return;
    }
    this.events.push({ name, payload: normalizePayload(payload) });
  }
  toJSON() {
    return {
      schemaVersion: 1,
      phases: this.phases.map((phase) => ({ ...phase, payload: clonePayload(phase.payload) })),
      events: this.events.map((event) => ({ ...event, payload: clonePayload(event.payload) }))
    };
  }
  writeReport(reportPath) {
    const targetPath = reportPath ?? this.reportPath;
    if (!targetPath) {
      return void 0;
    }
    const absolutePath = path3.resolve(targetPath);
    fs.mkdirSync(path3.dirname(absolutePath), { recursive: true });
    fs.writeFileSync(absolutePath, JSON.stringify(this.toJSON(), null, 2), "utf8");
    return absolutePath;
  }
};
function normalizePayload(payload) {
  if (isPlainObject(payload)) {
    return (
      /* SAFETY: asserted as PerfPayload. */
      { ...payload }
    );
  }
  if (Array.isArray(payload)) {
    return (
      /* SAFETY: asserted as PerfPayload. */
      [...payload]
    );
  }
  return (
    /* SAFETY: asserted as PerfPayload. */
    payload
  );
}
function clonePayload(payload) {
  if (isPlainObject(payload)) {
    return (
      /* SAFETY: asserted as PerfPayload. */
      { ...payload }
    );
  }
  if (Array.isArray(payload)) {
    return (
      /* SAFETY: asserted as PerfPayload. */
      [...payload]
    );
  }
  return (
    /* SAFETY: asserted as PerfPayload. */
    payload
  );
}
function mergePayload(existing, incoming) {
  if (incoming === void 0) {
    return (
      /* SAFETY: asserted as PerfPayload. */
      existing
    );
  }
  if (existing === void 0) {
    return normalizePayload(incoming);
  }
  if (isPlainObject(existing) && isPlainObject(incoming)) {
    const merged = { ...existing };
    for (const [key, value] of Object.entries(incoming)) {
      merged[key] = value;
    }
    return merged;
  }
  return normalizePayload(incoming);
}
function isPlainObject(value) {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

// src/platform/proc.ts
function serializeWorkerError(err) {
  const error = err instanceof Error ? err : new Error(String(err));
  const code = (
    /* SAFETY: every Error can carry Node's optional code field. */
    error.code
  );
  return {
    message: error.message,
    code: isRuntimeString(code) ? code : void 0,
    stack: error.stack
  };
}
function deserializeWorkerError(error) {
  const restored = Object.assign(new Error(error.message), { code: error.code });
  if (error.stack) {
    restored.stack = error.stack;
  }
  return restored;
}
function isIndependentLockWorkerData(value) {
  if (!isObjectOrNull(value) || value === null) {
    return false;
  }
  const record = (
    /* SAFETY: the object shape is checked field by field below. */
    value
  );
  return record.sodaIndependentLockWorker === true && isRuntimeString(record.lockTarget) && isRuntimeNumber(record.staleMs);
}
async function runIndependentLockWorker(data) {
  if (!parentPort) {
    return;
  }
  const port = parentPort;
  const { default: lockfile } = await import("./proper-lockfile-2QDEAQWX.js");
  let compromise = null;
  let release = null;
  try {
    release = await lockfile.lock(data.lockTarget, {
      retries: { retries: 50, factor: 1.2, minTimeout: 20, maxTimeout: 200 },
      stale: data.staleMs,
      onCompromised: (err) => {
        compromise = serializeWorkerError(err);
      }
    });
  } catch (err) {
    port.postMessage({ type: "acquire-error", error: serializeWorkerError(err) });
    port.close();
    return;
  }
  port.postMessage({ type: "acquired" });
  port.once("message", async (message) => {
    if (message.type !== "release") {
      return;
    }
    let releaseError = null;
    try {
      await release();
    } catch (err) {
      releaseError = serializeWorkerError(err);
    }
    port.postMessage({ type: "released", compromise, releaseError });
    port.close();
  });
}
if (!isMainThread && isIndependentLockWorkerData(workerData)) {
  void runIndependentLockWorker(workerData);
}
function acquireIndependentLock(lockTarget, staleMs) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL(import.meta.url), {
      // A file-backed worker cannot inherit --input-type from an embedding
      // `node -e` process. The module URL already defines how Node loads it.
      execArgv: process.execArgv.filter((arg) => !arg.startsWith("--input-type")),
      workerData: { sodaIndependentLockWorker: true, lockTarget, staleMs }
    });
    let acquired = false;
    let finished = false;
    let settleRelease = null;
    let terminalCompromise = null;
    const unexpectedExit = (message) => Object.assign(new Error(message), { code: "ECOMPROMISED" });
    worker.on("message", (message) => {
      if (message.type === "acquire-error") {
        finished = true;
        reject(deserializeWorkerError(message.error));
        return;
      }
      if (message.type === "acquired") {
        acquired = true;
        resolve({
          release: () => {
            if (terminalCompromise) {
              return Promise.resolve({ compromise: terminalCompromise, releaseError: null });
            }
            return new Promise((releaseResolve) => {
              settleRelease = releaseResolve;
              worker.postMessage({ type: "release" });
            });
          }
        });
        return;
      }
      finished = true;
      settleRelease?.({
        compromise: message.compromise ? deserializeWorkerError(message.compromise) : null,
        releaseError: message.releaseError ? deserializeWorkerError(message.releaseError) : null
      });
    });
    worker.on("error", (err) => {
      finished = true;
      if (!acquired) {
        reject(err);
      } else {
        terminalCompromise = unexpectedExit(`independent lock worker failed: ${err.message}`);
        settleRelease?.({ compromise: terminalCompromise, releaseError: null });
      }
    });
    worker.on("exit", (code) => {
      if (finished) {
        return;
      }
      const err = unexpectedExit(`independent lock worker exited before release completed (code ${code})`);
      if (!acquired) {
        reject(err);
      } else {
        terminalCompromise = err;
        settleRelease?.({ compromise: terminalCompromise, releaseError: null });
      }
    });
  });
}
var DEFAULT_MAX_GIT_BUFFER = 256 * 1024 * 1024;
var maxGitBuffer = DEFAULT_MAX_GIT_BUFFER;
var activeBackend = null;
var gitCallSeq = 0;
function gitVerb(args) {
  for (let i = 0; i < args.length; i += 1) {
    const token = args[i];
    if (token === "-c") {
      i += 1;
      continue;
    }
    if (token.startsWith("-")) {
      continue;
    }
    return token;
  }
  return "unknown";
}
function hiddenSpawnSyncOptions(options) {
  return {
    ...options,
    windowsHide: true
  };
}
function runProcessCommand(command, args, cwd) {
  const direct = spawnSync(command, args, hiddenSpawnSyncOptions({ cwd, windowsHide: true, stdio: ["ignore", "pipe", "pipe"], maxBuffer: maxGitBuffer }));
  if (process.platform !== "win32" || !direct.error) {
    return {
      status: isRuntimeNumber(direct.status) ? direct.status : null,
      stdout: isRuntimeString(direct.stdout) ? direct.stdout : direct.stdout?.toString("utf8") ?? "",
      stderr: isRuntimeString(direct.stderr) ? direct.stderr : direct.stderr?.toString("utf8") ?? "",
      error: (
        /* SAFETY: asserted as Error | undefined. */
        direct.error
      )
    };
  }
  const code = (
    /* SAFETY: asserted as NodeJS.ErrnoException. */
    direct.error.code
  );
  if (code === "ENOENT" || code === "EINVAL" || code === "UNKNOWN") {
    const fallbackCommand = resolveShellExecutable();
    const fallback = spawnSync(fallbackCommand, [normalizeShellPath(command), ...args], hiddenSpawnSyncOptions({
      cwd,
      windowsHide: true,
      stdio: ["ignore", "pipe", "pipe"],
      maxBuffer: maxGitBuffer
    }));
    return {
      status: isRuntimeNumber(fallback.status) ? fallback.status : null,
      stdout: isRuntimeString(fallback.stdout) ? fallback.stdout : fallback.stdout?.toString("utf8") ?? "",
      stderr: isRuntimeString(fallback.stderr) ? fallback.stderr : fallback.stderr?.toString("utf8") ?? "",
      error: (
        /* SAFETY: asserted as Error | undefined. */
        fallback.error
      )
    };
  }
  return {
    status: isRuntimeNumber(direct.status) ? direct.status : null,
    stdout: isRuntimeString(direct.stdout) ? direct.stdout : direct.stdout?.toString("utf8") ?? "",
    stderr: isRuntimeString(direct.stderr) ? direct.stderr : direct.stderr?.toString("utf8") ?? "",
    error: (
      /* SAFETY: asserted as Error | undefined. */
      direct.error
    )
  };
}
function runWindowsAttrib(args) {
  const result = spawnSync("attrib", args, hiddenSpawnSyncOptions({
    windowsHide: true,
    stdio: ["ignore", "pipe", "pipe"]
  }));
  return {
    status: isRuntimeNumber(result.status) ? result.status : null,
    stdout: isRuntimeString(result.stdout) ? result.stdout : result.stdout?.toString("utf8") ?? "",
    stderr: isRuntimeString(result.stderr) ? result.stderr : result.stderr?.toString("utf8") ?? "",
    error: (
      /* SAFETY: asserted as Error | undefined. */
      result.error
    )
  };
}
function spawnSyncWithShellFallback(tool, args, options) {
  const direct = spawnSync(tool, args, hiddenSpawnSyncOptions({ ...options, shell: false }));
  if (process.platform !== "win32" || !direct.error) {
    return direct;
  }
  const code = (
    /* SAFETY: asserted as NodeJS.ErrnoException. */
    direct.error.code
  );
  if (code === "ENOENT" || code === "EINVAL" || code === "UNKNOWN") {
    return spawnSync(tool, args, hiddenSpawnSyncOptions({ ...options, shell: true }));
  }
  return direct;
}
function normalizeShellPath(target) {
  if (process.platform !== "win32") {
    return target;
  }
  const normalized = target.replace(/\\/g, "/");
  const driveMatch = normalized.match(/^([a-zA-Z]):\/(.*)$/);
  if (driveMatch) {
    return `/${driveMatch[1].toLowerCase()}/${driveMatch[2]}`;
  }
  return normalized;
}
function resolveShellExecutable() {
  if (process.platform !== "win32") {
    return "sh";
  }
  const candidates = [
    process.env.GIT_BASH,
    process.env.GIT_SHELL,
    process.env.ProgramFiles ? path4.join(process.env.ProgramFiles, "Git", "bin", "bash.exe") : void 0,
    process.env["ProgramFiles(x86)"] ? path4.join(process.env["ProgramFiles(x86)"], "Git", "bin", "bash.exe") : void 0,
    process.env.SystemRoot ? path4.join(process.env.SystemRoot, "System32", "bash.exe") : void 0
  ];
  for (const candidate of candidates) {
    if (!candidate) {
      continue;
    }
    if (candidate === "bash" || candidate === "sh") {
      return candidate;
    }
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  return process.env.SystemRoot ? path4.join(process.env.SystemRoot, "System32", "bash.exe") : "bash";
}
function hiddenBrowserWindowSpawnOptions() {
  return {
    stdio: "ignore",
    windowsHide: true
  };
}
function setGitBackend(backend) {
  activeBackend = backend;
}
function requireGitBackend() {
  if (!activeBackend) {
    throw new Error(
      "soda: no git backend is set; the git boundary requires an explicit backend. Install RealGitBackend at startup (production) or a backend in the test before invoking git."
    );
  }
  return activeBackend;
}
var disabledGitHooksDir = null;
function disabledGitHooksPath() {
  if (disabledGitHooksDir === null) {
    disabledGitHooksDir = path4.join(os.tmpdir(), "soda-no-git-hooks").replace(/\\/g, "/");
  }
  const dir = disabledGitHooksDir;
  try {
    fs.mkdirSync(dir, { recursive: true });
  } catch {
  }
  clearDisabledGitHooksDir(dir);
  return dir;
}
function ensureDisabledGitHooksEmpty() {
  disabledGitHooksPath();
}
function clearDisabledGitHooksDir(dir) {
  try {
    for (const entry of fs.readdirSync(dir)) {
      try {
        fs.rmSync(path4.join(dir, entry), { recursive: true, force: true });
      } catch {
      }
    }
  } catch {
  }
}
function sodaOwnsLifecycleHook(args) {
  const verb = gitVerb(args);
  return verb === "checkout" || verb === "merge";
}
function readConfiguredGitHooksPath(cwd, args = []) {
  const perf = getActivePerf();
  perf?.startSpan("git-hooks-path");
  try {
    if (!fs.existsSync(path4.join(cwd, ".git"))) {
      return null;
    }
    const interlockMeta = readInterlockMeta(repoWorkspaceDir(cwd));
    if (!interlockMeta) {
      return null;
    }
    if (sodaOwnsLifecycleHook(args)) {
      return null;
    }
    return interlockMeta.resolvedHooksPath.replace(/\\/g, "/");
  } finally {
    perf?.endSpan("git-hooks-path");
  }
}
function resolveRepoHooksPath(cwd) {
  if (!fs.existsSync(path4.join(cwd, ".git"))) {
    return path4.join(cwd, ".git", "hooks");
  }
  const interlockMeta = readInterlockMeta(repoWorkspaceDir(cwd));
  if (interlockMeta) {
    return interlockMeta.resolvedHooksPath;
  }
  const configuredHooksPath = readConfiguredGitHooksPath(cwd);
  if (configuredHooksPath) {
    return configuredHooksPath;
  }
  return path4.join(cwd, ".git", "hooks");
}
function trustedGitArgs(configuredHooksPath) {
  const hooksPath = configuredHooksPath ?? disabledGitHooksPath();
  return ["-c", `core.hooksPath=${hooksPath}`, "-c", "soda.gitInterlock.allow=true"];
}
function trustedGitPrefix(cwd) {
  return trustedGitArgs(readConfiguredGitHooksPath(cwd));
}
function trustedGitEnvFor(configuredHooksPath, env) {
  const resolvedEnv = env ? { ...process.env, ...env } : { ...process.env };
  if (configuredHooksPath) {
    resolvedEnv.SODA_GIT_INTERLOCK_ALLOW = "1";
    resolvedEnv.GIT_CONFIG_COUNT = "1";
    resolvedEnv.GIT_CONFIG_KEY_0 = "soda.gitInterlock.allow";
    resolvedEnv.GIT_CONFIG_VALUE_0 = "true";
  }
  return resolvedEnv;
}
var gitSpawnWarn = null;
function setGitSpawnWarn(write) {
  gitSpawnWarn = write;
}
function warnGitSpawn(args) {
  gitSpawnWarn?.(`soda: git spawn: git ${args.join(" ")}
`);
}
function realGritsSlotRun(gritsModuleUrl, slot, context, opts) {
  const script = "const chunks=[];for await (const chunk of process.stdin) chunks.push(chunk);const payload=JSON.parse(Buffer.concat(chunks).toString('utf8'));const {git}=await import(payload.gritsModuleUrl);try{const stdout=await git[payload.slot](payload.context);process.stdout.write(JSON.stringify({ok:true,stdout}));}catch(cause){const error=cause instanceof Error ? cause.message : String(cause);process.stdout.write(JSON.stringify({ok:false,error}));}";
  const r = spawnSync(
    process.execPath,
    ["--input-type=module", "-e", script],
    hiddenSpawnSyncOptions({
      cwd: opts.cwd,
      env: opts.env ? { ...process.env, ...opts.env } : process.env,
      input: Buffer.from(JSON.stringify({ gritsModuleUrl, slot, context }), "utf8"),
      maxBuffer: maxGitBuffer
    })
  );
  if (r.error) {
    throw r.error;
  }
  if ((r.status ?? -1) !== 0) {
    throw new Error(r.stderr?.toString("utf8") || `grits slot ${slot} exited ${r.status}`);
  }
  const parsed = JSON.parse((r.stdout ?? Buffer.alloc(0)).toString("utf8"));
  if (!isObjectOrNull(parsed) || parsed === null) {
    throw new Error(`grits slot ${slot} returned a non-object payload`);
  }
  const record = parsed;
  if (record.ok !== true) {
    throw new Error(isRuntimeString(record.error) ? record.error : `grits slot ${slot} failed`);
  }
  return {
    status: 0,
    stdout: Buffer.from(isRuntimeString(record.stdout) ? record.stdout : "", "utf8"),
    stderr: r.stderr?.toString("utf8") ?? ""
  };
}
function realGitRun(args, opts) {
  warnGitSpawn(args);
  const configuredHooksPath = readConfiguredGitHooksPath(opts.cwd, args);
  const r = spawnSync("git", [...trustedGitArgs(configuredHooksPath), ...args], hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: trustedGitEnvFor(configuredHooksPath, opts.env),
    input: opts.stdin,
    maxBuffer: maxGitBuffer
  }));
  if (r.error) {
    throw r.error;
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? ""
  };
}
async function realGitRunAsync(args, opts) {
  warnGitSpawn(args);
  const configuredHooksPath = readConfiguredGitHooksPath(opts.cwd, args);
  return new Promise((resolve, reject) => {
    const child = spawn("git", [...trustedGitArgs(configuredHooksPath), ...args], {
      cwd: opts.cwd,
      env: trustedGitEnvFor(configuredHooksPath, opts.env),
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"]
    });
    const stdoutChunks = [];
    const stderrChunks = [];
    child.stdout.on("data", (chunk) => {
      stdoutChunks.push(chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderrChunks.push(chunk);
    });
    child.on("error", reject);
    child.on("close", (code) => {
      resolve({
        status: code ?? -1,
        stdout: Buffer.concat(stdoutChunks),
        stderr: Buffer.concat(stderrChunks).toString("utf8")
      });
    });
    if (opts.stdin) {
      child.stdin.end(opts.stdin);
    } else {
      child.stdin.end();
    }
  });
}
async function realGitRunStreamAsync(args, opts, onChunk) {
  warnGitSpawn(args);
  const configuredHooksPath = readConfiguredGitHooksPath(opts.cwd, args);
  return new Promise((resolve, reject) => {
    const child = spawn("git", [...trustedGitArgs(configuredHooksPath), ...args], {
      cwd: opts.cwd,
      env: trustedGitEnvFor(configuredHooksPath, opts.env),
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"]
    });
    const stderrChunks = [];
    let failure;
    child.stdout.on("data", (chunk) => {
      if (failure !== void 0) {
        return;
      }
      try {
        onChunk(chunk);
      } catch (err) {
        failure = err;
        child.kill();
      }
    });
    child.stderr.on("data", (chunk) => {
      stderrChunks.push(chunk);
    });
    child.on("error", reject);
    child.on("close", (code) => {
      if (failure !== void 0) {
        reject(failure);
        return;
      }
      resolve({
        status: code ?? -1,
        stderr: Buffer.concat(stderrChunks).toString("utf8")
      });
    });
    if (opts.stdin) {
      child.stdin.end(opts.stdin);
    } else {
      child.stdin.end();
    }
  });
}
function realUserGitRun(args, opts) {
  warnGitSpawn(args);
  const r = spawnSync("git", args, hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: opts.env ? { ...process.env, ...opts.env } : process.env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer
  }));
  if (r.error) {
    throw r.error;
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? ""
  };
}
function runGitRaw(args, opts) {
  const exec = () => requireGitBackend().run(args, opts);
  const perf = getActivePerf();
  if (!perf) {
    return exec();
  }
  const verb = gitVerb(args);
  const seq = gitCallSeq++;
  const pathCount = args.filter((a) => !a.startsWith("-")).length;
  perf.startSpan("git:" + verb, { seq, argv: args, pathCount });
  let result;
  try {
    result = exec();
    return result;
  } finally {
    perf.endSpan("git:" + verb, { exitCode: result ? result.status : void 0 });
  }
}
async function runGitRawAsync(args, opts) {
  const exec = () => {
    const backend = requireGitBackend();
    return backend.runAsync ? backend.runAsync(args, opts) : Promise.resolve(backend.run(args, opts));
  };
  const perf = getActivePerf();
  if (!perf) {
    return exec();
  }
  const verb = gitVerb(args);
  const seq = gitCallSeq++;
  const pathCount = args.filter((a) => !a.startsWith("-")).length;
  perf.startSpan("git:" + verb, { seq, argv: args, pathCount });
  let result;
  try {
    result = await exec();
    return result;
  } finally {
    perf.endSpan("git:" + verb, { exitCode: result ? result.status : void 0 });
  }
}
async function runGitStreamAsync(args, opts, onChunk) {
  const exec = async () => {
    const backend = requireGitBackend();
    if (backend.runStreamAsync) {
      return backend.runStreamAsync(args, opts, onChunk);
    }
    const result2 = backend.runAsync ? await backend.runAsync(args, opts) : backend.run(args, opts);
    if (result2.stdout.length > 0) {
      onChunk(result2.stdout);
    }
    return { status: result2.status, stderr: result2.stderr };
  };
  const perf = getActivePerf();
  if (!perf) {
    return exec();
  }
  const verb = gitVerb(args);
  const seq = gitCallSeq++;
  const pathCount = args.filter((a) => !a.startsWith("-")).length;
  perf.startSpan("git:" + verb, { seq, argv: args, pathCount });
  let result;
  try {
    result = await exec();
    return result;
  } finally {
    perf.endSpan("git:" + verb, { exitCode: result ? result.status : void 0 });
  }
}
function initRepository(repoRoot, opts = { cwd: repoRoot }) {
  const backend = requireGitBackend();
  if (backend.init) {
    return backend.init(repoRoot, opts);
  }
  const root = path4.resolve(repoRoot);
  if (fs.existsSync(root) && fs.statSync(root).isDirectory() && fs.existsSync(path4.join(root, ".git"))) {
    return { status: 0, stdout: "", stderr: "" };
  }
  warnGitSpawn(["init", "--initial-branch=main"]);
  return commandResult(spawnSync("git", ["init", "--initial-branch=main"], hiddenSpawnSyncOptions({
    cwd: root,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer
  })));
}
function cloneRepository(repoUrl, targetPath, opts) {
  const backend = requireGitBackend();
  if (backend.clone) {
    return backend.clone(repoUrl, targetPath, opts);
  }
  warnGitSpawn(["clone", repoUrl, targetPath]);
  return commandResult(spawnSync("git", ["clone", repoUrl, targetPath], hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer
  })));
}
function connectRepository(repoUrl, repoRoot, opts = { cwd: repoRoot }) {
  const backend = requireGitBackend();
  if (backend.connect) {
    return backend.connect(repoUrl, repoRoot, opts);
  }
  const env = opts.env ?? process.env;
  warnGitSpawn(["remote", "get-url", "origin"]);
  const check = spawnSync("git", [...trustedGitPrefix(repoRoot), "remote", "get-url", "origin"], hiddenSpawnSyncOptions({
    cwd: repoRoot,
    env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer
  }));
  let result;
  if ((check.status ?? -1) === 0) {
    warnGitSpawn(["remote", "set-url", "origin", repoUrl]);
    result = spawnSync("git", [...trustedGitPrefix(repoRoot), "remote", "set-url", "origin", repoUrl], hiddenSpawnSyncOptions({
      cwd: repoRoot,
      env,
      input: opts.stdin,
      maxBuffer: maxGitBuffer
    }));
  } else {
    warnGitSpawn(["remote", "add", "origin", repoUrl]);
    result = spawnSync("git", [...trustedGitPrefix(repoRoot), "remote", "add", "origin", repoUrl], hiddenSpawnSyncOptions({
      cwd: repoRoot,
      env,
      input: opts.stdin,
      maxBuffer: maxGitBuffer
    }));
  }
  if ((result.status ?? -1) !== 0) {
    return commandResult(result);
  }
  warnGitSpawn(["fetch", "origin"]);
  return commandResult(spawnSync("git", [...trustedGitPrefix(repoRoot), "fetch", "origin"], hiddenSpawnSyncOptions({
    cwd: repoRoot,
    env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer
  })));
}
function commandResult(r) {
  return {
    status: r.status ?? -1,
    stdout: (r.stdout ?? Buffer.alloc(0)).toString("utf8"),
    stderr: (r.stderr ?? Buffer.alloc(0)).toString("utf8")
  };
}
function launchDetachedVdiffWorker(command, args, readyChannel) {
  const stdio = readyChannel ? ["ignore", "ignore", "ignore", "pipe"] : ["ignore", "ignore", "ignore", "ignore"];
  const child = spawn(
    command,
    args,
    /* SAFETY: asserted as SpawnOptions. */
    {
      ...hiddenBrowserWindowSpawnOptions(),
      stdio,
      detached: true,
      windowsHide: true
    }
  );
  if (readyChannel && child.stdio[3]) {
    const readyPipe = (
      /* SAFETY: asserted as DetachedVdiffReadyPipe. */
      child.stdio[3]
    );
    readyPipe.on("data", (chunk) => {
      const text = Buffer.isBuffer(chunk) ? chunk.toString("utf8") : String(chunk);
      if (!readyChannel.write(text)) {
        readyPipe.destroy();
        readyChannel.close?.();
      }
    });
    readyPipe.on("close", () => {
      readyChannel.close?.();
    });
    readyPipe.on("end", () => {
      readyChannel.close?.();
    });
    readyPipe.on("error", () => {
      readyChannel.close?.();
    });
    readyPipe.unref?.();
    child.unref();
    return { ok: true, pid: child.pid ?? void 0, closeReadyChannel: () => readyPipe.destroy() };
  }
  child.unref();
  return { ok: true, pid: child.pid ?? void 0 };
}
function terminateDetachedVdiffWorker(pid) {
  if (!isRuntimeNumber(pid)) {
    return false;
  }
  try {
    return process.kill(pid);
  } catch {
    return false;
  }
}
function launchBrowserWindow(command, args) {
  const backend = requireGitBackend();
  if (backend.launchWindow) {
    return backend.launchWindow(args[args.length - 1] ?? "");
  }
  const child = spawn(command, args, hiddenBrowserWindowSpawnOptions());
  child.unref();
  return { ok: true, pid: child.pid };
}
function runNpm(args, cwd) {
  const backend = requireGitBackend();
  if (backend.selfBuild) {
    return backend.selfBuild(cwd);
  }
  return commandResult(
    spawnSync("npm", args, hiddenSpawnSyncOptions({ cwd, shell: process.platform === "win32", maxBuffer: maxGitBuffer }))
  );
}
function runSetup(tool, args, cwd, timeoutMs = 6e5) {
  const backend = requireGitBackend();
  if (backend.runSetup) {
    return backend.runSetup(tool, args, cwd);
  }
  const r = spawnSync(tool, args, hiddenSpawnSyncOptions({
    cwd,
    shell: process.platform === "win32",
    timeout: timeoutMs,
    maxBuffer: maxGitBuffer
  }));
  if (r.error) {
    const timedOut = (
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      r.error.code === "ETIMEDOUT" || r.signal === "SIGTERM"
    );
    return { status: timedOut ? 124 : -1, stdout: "", stderr: r.error.message };
  }
  return commandResult(r);
}
function runCheck(tool, args, cwd, timeoutMs = 6e5, env) {
  const backend = requireGitBackend();
  if (backend.runCheck) {
    return backend.runCheck(tool, args, cwd, timeoutMs, env);
  }
  return realRunCheck(tool, args, cwd, timeoutMs, env);
}
function realRunCheck(tool, args, cwd, timeoutMs = 6e5, env) {
  const r = spawnSyncWithShellFallback(tool, args, {
    cwd,
    env,
    timeout: timeoutMs,
    maxBuffer: maxGitBuffer
  });
  if (r.error) {
    const timedOut = (
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      r.error.code === "ETIMEDOUT" || r.signal === "SIGTERM"
    );
    return { status: timedOut ? 124 : -1, stdout: "", stderr: r.error.message };
  }
  return commandResult(r);
}

// src/git/head.ts
function readHeadDirect(repoRoot) {
  const gitDir = resolveGitDir(repoRoot);
  const backend = requireGitBackend();
  const ownsRepo = backend.hasRepo?.(repoRoot);
  if (ownsRepo === false) {
    const { sha: sha2, ref: ref2 } = readHeadShaRef(repoRoot);
    return { sha: sha2, ref: ref2, gitDir };
  }
  const { sha, ref } = backend.readHead(repoRoot);
  return { sha, ref, gitDir };
}
function readHeadShaRef(repoRoot) {
  const gitDir = resolveGitDir(repoRoot);
  const headFile = path5.join(gitDir, "HEAD");
  const head = fs.readFileSync(headFile, "utf8").trim();
  if (head.startsWith("ref: ")) {
    const ref = head.substring(5).trim();
    const sha = resolveRefDirect(gitDir, ref) ?? resolveCommonRefDirect(gitDir, ref);
    return { sha, ref };
  }
  return { sha: head || null, ref: null };
}
function resolveGitDir(repoRoot) {
  const dotGit = path5.join(repoRoot, ".git");
  const stat = fs.statSync(dotGit);
  if (stat.isDirectory()) {
    return dotGit;
  }
  const content = fs.readFileSync(dotGit, "utf8").trim();
  const line = content.split(/\r?\n/).find((l) => l.startsWith("gitdir: "));
  if (!line) {
    throw new Error(`Invalid .git file at ${dotGit}: missing gitdir: directive`);
  }
  const gd = line.substring("gitdir: ".length).trim();
  return path5.isAbsolute(gd) ? gd : path5.resolve(repoRoot, gd);
}
function resolveRefDirect(gitDir, ref) {
  const loose = path5.join(gitDir, ...ref.split("/"));
  if (fs.existsSync(loose)) {
    return fs.readFileSync(loose, "utf8").trim();
  }
  const packed = path5.join(gitDir, "packed-refs");
  if (!fs.existsSync(packed)) {
    return null;
  }
  const content = fs.readFileSync(packed, "utf8");
  for (const line of content.split(/\r?\n/)) {
    if (!line || line.startsWith("#") || line.startsWith("^")) {
      continue;
    }
    const [sha, name] = line.split(/\s+/);
    if (name === ref) {
      return sha;
    }
  }
  return null;
}
function resolveCommonRefDirect(gitDir, ref) {
  const commonDirFile = path5.join(gitDir, "commondir");
  if (!fs.existsSync(commonDirFile)) {
    return null;
  }
  const commonDir = fs.readFileSync(commonDirFile, "utf8").trim();
  const commonGitDir = path5.isAbsolute(commonDir) ? commonDir : path5.resolve(gitDir, commonDir);
  if (commonGitDir === gitDir) {
    return null;
  }
  return resolveRefDirect(commonGitDir, ref);
}
var SHA_HEX = /^[0-9a-f]{40,64}$/;
function resolveRefViaFs(repoRoot, ref) {
  const gitDir = resolveGitDir(repoRoot);
  const sha = resolveRefDirect(gitDir, ref) ?? resolveCommonRefDirect(gitDir, ref);
  return sha && SHA_HEX.test(sha) ? sha : null;
}
function worktreeName(repoRoot) {
  const dotGit = path5.join(repoRoot, ".git");
  const stat = fs.statSync(dotGit);
  if (stat.isDirectory()) {
    return "main";
  }
  const gitDir = resolveGitDir(repoRoot);
  return path5.basename(gitDir);
}
function mainGitDir(repoRoot) {
  const dotGit = path5.join(repoRoot, ".git");
  const stat = fs.statSync(dotGit);
  if (stat.isDirectory()) {
    return dotGit;
  }
  const wtGitDir = resolveGitDir(repoRoot);
  const commondir = path5.join(wtGitDir, "commondir");
  if (fs.existsSync(commondir)) {
    const rel = fs.readFileSync(commondir, "utf8").trim();
    return path5.isAbsolute(rel) ? rel : path5.resolve(wtGitDir, rel);
  }
  return path5.resolve(wtGitDir, "..", "..");
}
function readRemoteHeadBranchDirect(repoRoot, remote = "origin") {
  const refPath = path5.join(mainGitDir(repoRoot), "refs", "remotes", remote, "HEAD");
  if (!fs.existsSync(refPath)) {
    return null;
  }
  const value = fs.readFileSync(refPath, "utf8").trim();
  const prefix = `ref: refs/remotes/${remote}/`;
  if (!value.startsWith(prefix)) {
    return null;
  }
  return value.slice(prefix.length).trim() || null;
}

export {
  readHeadDirect,
  readHeadShaRef,
  resolveGitDir,
  resolveRefDirect,
  resolveRefViaFs,
  worktreeName,
  mainGitDir,
  readRemoteHeadBranchDirect,
  findRepoRoot,
  repoWorkspaceDir,
  metaPath,
  isWorkspaceInitialized,
  counterPath,
  streamsPath,
  gitInterlockHooksDir,
  worktreesRoot,
  shelvesRoot,
  reviewSessionsRoot,
  reviewSessionDir,
  worktreeDir,
  pendingPath,
  statePath,
  conflictsPath,
  mergeTransactionPath,
  unsubmitTransactionPath,
  resolutionCachePath,
  carryJournalPath,
  carryGuardDir,
  unsubmitGuardDir,
  submitAtomicDir,
  scratchIndexPath,
  clonePrefixFor,
  ensureDir,
  ensureRepoLayout,
  ensureSdExcluded,
  buildGitInterlockProvenanceRecord,
  recordGitInterlockProvenance,
  readGitInterlockProvenance,
  compareAndSwapGitInterlockProvenance,
  createPerfSink,
  runWithPerf,
  getActivePerf,
  acquireIndependentLock,
  runProcessCommand,
  runWindowsAttrib,
  setGitBackend,
  requireGitBackend,
  ensureDisabledGitHooksEmpty,
  resolveRepoHooksPath,
  setGitSpawnWarn,
  realGritsSlotRun,
  realGitRun,
  realGitRunAsync,
  realGitRunStreamAsync,
  realUserGitRun,
  runGitRaw,
  runGitRawAsync,
  runGitStreamAsync,
  initRepository,
  cloneRepository,
  connectRepository,
  launchDetachedVdiffWorker,
  terminateDetachedVdiffWorker,
  launchBrowserWindow,
  runNpm,
  runSetup,
  runCheck
};
