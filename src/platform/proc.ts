// Process facet: the single indirection every git invocation and direct .git
// ref read flows through. An explicit backend is always required: production
// installs RealGitBackend at startup, so git runs as a real subprocess and
// HEAD/ref reads use the filesystem; MemoryPal binds an in-memory backend so
// the same calls are served without spawning git. A null backend is an
// initialization bug that fails loud, never a silent real-git fallback.

import { spawnSync, spawn, type SpawnOptions, type SpawnSyncOptionsWithBufferEncoding } from "node:child_process";
import os from "node:os";
import path from "node:path";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";
import { fs, getHostFs } from "./hostFs.js";
import { acquireOperationLock, LOCK_RETRIES, type OperationLockMode } from "./operationLock.js";
import { readInterlockMeta } from "../git/interlockMeta.js";
import { repoWorkspaceDir } from "../workspace/paths.js";
import { getActivePerf } from "./perf.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";
import type { GritsPalContext } from "../grits/types.js";

interface DetachedVdiffReadyPipe extends NodeJS.ReadableStream {
  on(event: "data", listener: <TUnparsed>(chunk: TUnparsed) => void): this;
  on(event: "close", listener: () => void): this;
  on(event: "end", listener: () => void): this;
  on(event: "error", listener: (err: Error) => void): this;
  destroy(): this;
  unref?(): void;
}

export type SetupTool = "npm" | "yarn" | "pnpm" | "rush" | "corepack";

export interface ProcResult {
  status: number;
  stdout: Buffer;
  stderr: string;
}

export interface ProcRunOpts {
  cwd: string;
  stdin?: Buffer;
  env?: NodeJS.ProcessEnv;
}

/**
 * Result of a streamed git run. stdout is absent by design: it was already
 * delivered chunk by chunk, and re-materializing it would defeat the point.
 */
export interface GitStreamResult {
  status: number;
  stderr: string;
}

export interface CommandResult {
  status: number;
  stdout: string;
  stderr: string;
}

export interface IndependentLockOutcome {
  compromise: NodeJS.ErrnoException | null;
  releaseError: NodeJS.ErrnoException | null;
}

export interface IndependentLockLease {
  release(): Promise<IndependentLockOutcome>;
}

interface SerializedWorkerError {
  name: string;
  message: string;
  code?: string;
  stack?: string;
}

interface IndependentLockWorkerData {
  sodaIndependentLockWorker: true;
  lockTarget: string;
  staleMs: number;
  operationMode?: OperationLockMode;
  worktree?: string;
}

interface IndependentLockReleaseMessage {
  type: "release";
}

type IndependentLockWorkerMessage =
  | { type: "acquired" }
  | { type: "acquire-error"; error: SerializedWorkerError }
  | {
      type: "released";
      compromise: SerializedWorkerError | null;
      releaseError: SerializedWorkerError | null;
    };

function serializeWorkerError<TUnparsed>(err: TUnparsed): SerializedWorkerError {
  const error = err instanceof Error ? err : new Error(String(err));
  const code = (/* SAFETY: every Error can carry Node's optional code field. */ error as NodeJS.ErrnoException).code;
  return {
    name: error.name,
    message: error.message,
    code: isRuntimeString(code) ? code : undefined,
    stack: error.stack,
  };
}

function deserializeWorkerError(error: SerializedWorkerError): NodeJS.ErrnoException {
  const restored = Object.assign(new Error(error.message), { name: error.name, code: error.code });
  if (error.stack) {
    restored.stack = error.stack;
  }
  return restored;
}

function isIndependentLockWorkerData<TUnparsed>(value: TUnparsed): value is TUnparsed & IndependentLockWorkerData {
  if (!isObjectOrNull(value) || value === null) {
    return false;
  }
  const record = /* SAFETY: the object shape is checked field by field below. */ value as {
    sodaIndependentLockWorker?: unknown;
    lockTarget?: unknown;
    staleMs?: unknown;
    operationMode?: unknown;
    worktree?: unknown;
  };
  return record.sodaIndependentLockWorker === true && isRuntimeString(record.lockTarget) && isRuntimeNumber(record.staleMs)
    && (record.operationMode === undefined || record.operationMode === "shared" || record.operationMode === "exclusive")
    && (record.worktree === undefined || isRuntimeString(record.worktree));
}

async function runIndependentLockWorker(data: IndependentLockWorkerData): Promise<void> {
  if (!parentPort) {
    return;
  }
  const port = parentPort;
  const { default: lockfile } = await import("proper-lockfile");
  let compromise: SerializedWorkerError | null = null;
  let release: (() => Promise<void>) | null = null;
  try {
    const onCompromised = (err: Error) => {
      compromise = serializeWorkerError(err);
    };
    release = data.operationMode
      ? await acquireOperationLock(path.dirname(data.lockTarget), data.operationMode, getHostFs(), data.staleMs, onCompromised, data.worktree)
      : await lockfile.lock(data.lockTarget, {
        retries: LOCK_RETRIES,
        stale: data.staleMs,
        onCompromised,
      });
  } catch (err) {
    port.postMessage({ type: "acquire-error", error: serializeWorkerError(err) } satisfies IndependentLockWorkerMessage);
    port.close();
    return;
  }
  port.postMessage({ type: "acquired" } satisfies IndependentLockWorkerMessage);
  port.once("message", async (message: IndependentLockReleaseMessage) => {
    if (message.type !== "release") {
      return;
    }
    let releaseError: SerializedWorkerError | null = null;
    try {
      await release!();
    } catch (err) {
      releaseError = serializeWorkerError(err);
    }
    port.postMessage({ type: "released", compromise, releaseError } satisfies IndependentLockWorkerMessage);
    port.close();
  });
}

if (!isMainThread && isIndependentLockWorkerData(workerData)) {
  void runIndependentLockWorker(workerData);
}

/**
 * Acquire a proper-lockfile lease in an independent event loop. The worker owns
 * the only lock and its update timer, so synchronous work on the main thread
 * cannot stop the heartbeat. A process exit also ends the worker and leaves the
 * marker to the normal stale-lock recovery window.
 */
export function acquireIndependentLock(
  lockTarget: string,
  staleMs: number,
  operationMode?: OperationLockMode,
  worktree?: string,
): Promise<IndependentLockLease> {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL(import.meta.url), {
      // A file-backed worker cannot inherit --input-type from an embedding
      // `node -e` process. The module URL already defines how Node loads it.
      execArgv: process.execArgv.filter((arg) => !arg.startsWith("--input-type")),
      workerData: { sodaIndependentLockWorker: true, lockTarget, staleMs, operationMode, worktree } satisfies IndependentLockWorkerData,
    });
    let acquired = false;
    let finished = false;
    let settleRelease: ((outcome: IndependentLockOutcome) => void) | null = null;
    let terminalCompromise: NodeJS.ErrnoException | null = null;

    const unexpectedExit = (message: string): NodeJS.ErrnoException =>
      Object.assign(new Error(message), { code: "ECOMPROMISED" });

    worker.on("message", (message: IndependentLockWorkerMessage) => {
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
            return new Promise<IndependentLockOutcome>((releaseResolve) => {
              settleRelease = releaseResolve;
              worker.postMessage({ type: "release" });
            });
          },
        });
        return;
      }
      finished = true;
      settleRelease?.({
        compromise: message.compromise ? deserializeWorkerError(message.compromise) : null,
        releaseError: message.releaseError ? deserializeWorkerError(message.releaseError) : null,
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

export interface WindowLaunch {
  ok: boolean;
  launcher?: string;
  pid?: number;
  error?: string;
}

export interface DetachedVdiffWorkerLaunch {
  ok: boolean;
  pid?: number;
  error?: string;
  closeReadyChannel?: () => void;
}

interface DetachedVdiffReadyChannel {
  write(chunk: string): boolean;
  close?: () => void;
}

/**
 * The platform boundary. Every process/git/system interaction soda performs
 * flows through one of these NAMED operations. There is deliberately no generic
 * spawn: a new capability is a new named method, never an open-ended escape. In
 * production RealGitBackend serves each op for real; MemoryPal binds a backend
 * that serves them in-process. requireGitBackend fails loud when none is set,
 * so there is no implicit real-git fallback.
 */
export interface GitBackend {
  run(args: string[], opts: ProcRunOpts): ProcResult;
  runAsync?(args: string[], opts: ProcRunOpts): Promise<ProcResult>;
  /**
   * Run git and deliver stdout as it arrives instead of buffering it. Optional:
   * a backend that omits this still works, because runGitStreamAsync falls back
   * to the buffered path and delivers the whole result as one chunk.
   */
  runStreamAsync?(args: string[], opts: ProcRunOpts, onChunk: (chunk: Buffer) => void): Promise<GitStreamResult>;
  runUserGit?(args: string[], opts: ProcRunOpts): ProcResult;
  readHead(repoRoot: string): { sha: string | null; ref: string | null };
  hasRepo?(repoRoot: string): boolean;
  /** Initialize a repository at repoRoot. Optional; defaults real. */
  init?(repoRoot: string, opts: ProcRunOpts): CommandResult;
  /** Clone repoUrl into targetPath. Optional; defaults real. */
  clone?(repoUrl: string, targetPath: string, opts: ProcRunOpts): CommandResult;
  /** Connect repoRoot to repoUrl as origin. Optional; defaults real. */
  connect?(repoUrl: string, repoRoot: string, opts: ProcRunOpts): CommandResult;
  /** Self-update: pull the install dir fast-forward. Optional; defaults real. */
  selfUpdate?(repoRoot: string): CommandResult;
  /** Self-update: install deps + build. Optional; defaults real. */
  selfBuild?(repoRoot: string): CommandResult;
  /** Run a package-manager install/build. Optional; defaults real. */
  runSetup?(tool: SetupTool, args: string[], cwd: string): CommandResult;
  /** Run an arbitrary user-configured check command in a worktree. Optional; defaults real. */
  runCheck?(tool: string, args: string[], cwd: string, timeoutMs?: number, env?: NodeJS.ProcessEnv): CommandResult;
  /** Open a vdiff browser window for url. Optional; defaults real. */
  launchWindow?(url: string): WindowLaunch;
}

// The synchronous git path buffers a whole command's stdout in memory, so this
// cap is what makes an oversized read fail loudly instead of truncating. It is
// a seam rather than a constant so the contracts that pin the over-buffer
// branch can prove it against a small blob. Without the seam each of those two
// contracts has to push 257MB through allocation, disk, zlib and read-back on
// every single test run just to cross a fixed 256MB line.
const DEFAULT_MAX_GIT_BUFFER = 256 * 1024 * 1024;
let maxGitBuffer = DEFAULT_MAX_GIT_BUFFER;

/** Bytes of stdout the synchronous git path will buffer before failing. */
export function maxGitBufferBytes(): number {
  return maxGitBuffer;
}

/**
 * Override the synchronous git stdout cap. Pass no argument to restore the
 * default. Callers must restore it in a finally block, because the bound is
 * process-wide and every later sync git call observes it.
 */
export function setMaxGitBuffer(bytes: number = DEFAULT_MAX_GIT_BUFFER): void {
  maxGitBuffer = bytes;
}

let activeBackend: GitBackend | null = null;
let gitCallSeq = 0;

function gitVerb(args: string[]): string {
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

// Windows process launches can flash console windows unless hidden explicitly.
// Keep every subprocess behind this guarded seam.
export function hiddenSpawnSyncOptions(options: SpawnSyncOptionsWithBufferEncoding): SpawnSyncOptionsWithBufferEncoding {
  return {
    ...options,
    windowsHide: true,
  };
}

export interface RunProcessResult {
  status: number | null;
  stdout: string;
  stderr: string;
  error?: Error;
}

export function runProcessCommand(command: string, args: string[], cwd: string): RunProcessResult {
  const direct = spawnSync(command, args, hiddenSpawnSyncOptions({ cwd, windowsHide: true, stdio: ["ignore", "pipe", "pipe"], maxBuffer: maxGitBuffer }));
  if (process.platform !== "win32" || !direct.error) {
    return {
      status: isRuntimeNumber(direct.status) ? direct.status : null,
      stdout: isRuntimeString(direct.stdout) ? direct.stdout : direct.stdout?.toString("utf8") ?? "",
      stderr: isRuntimeString(direct.stderr) ? direct.stderr : direct.stderr?.toString("utf8") ?? "",
      error: /* SAFETY: asserted as Error | undefined. */ direct.error as Error | undefined,
    };
  }
  const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ direct.error as NodeJS.ErrnoException).code;
  if (code === "ENOENT" || code === "EINVAL" || code === "UNKNOWN") {
    const fallbackCommand = resolveShellExecutable();
    const fallback = spawnSync(fallbackCommand, [normalizeShellPath(command), ...args], hiddenSpawnSyncOptions({
      cwd,
      windowsHide: true,
      stdio: ["ignore", "pipe", "pipe"],
      maxBuffer: maxGitBuffer,
    }));
    return {
      status: isRuntimeNumber(fallback.status) ? fallback.status : null,
      stdout: isRuntimeString(fallback.stdout) ? fallback.stdout : fallback.stdout?.toString("utf8") ?? "",
      stderr: isRuntimeString(fallback.stderr) ? fallback.stderr : fallback.stderr?.toString("utf8") ?? "",
      error: /* SAFETY: asserted as Error | undefined. */ fallback.error as Error | undefined,
    };
  }
  return {
    status: isRuntimeNumber(direct.status) ? direct.status : null,
    stdout: isRuntimeString(direct.stdout) ? direct.stdout : direct.stdout?.toString("utf8") ?? "",
    stderr: isRuntimeString(direct.stderr) ? direct.stderr : direct.stderr?.toString("utf8") ?? "",
    error: /* SAFETY: asserted as Error | undefined. */ direct.error as Error | undefined,
  };
}

// Windows attrib is a system binary. Do not route it through the Git-bash shell
// fallback used for package-manager shims. That path fails with ENOENT when bash
// is missing and turns a working hidden-attribute probe into a doctor failure.
export function runWindowsAttrib(args: string[]): RunProcessResult {
  const result = spawnSync("attrib", args, hiddenSpawnSyncOptions({
    windowsHide: true,
    stdio: ["ignore", "pipe", "pipe"],
  }));
  return {
    status: isRuntimeNumber(result.status) ? result.status : null,
    stdout: isRuntimeString(result.stdout) ? result.stdout : result.stdout?.toString("utf8") ?? "",
    stderr: isRuntimeString(result.stderr) ? result.stderr : result.stderr?.toString("utf8") ?? "",
    error: /* SAFETY: asserted as Error | undefined. */ result.error as Error | undefined,
  };
}

// Run a command trying the direct launch first, then retrying through a shell
// only when Windows fails to resolve the executable. A bare binary like `node`
// runs fine without a shell, but a Windows package-manager shim like `npm.cmd`
// is not found by spawnSync without one and surfaces ENOENT/EINVAL/UNKNOWN. The
// shell retry never changes cwd, so a check always runs where the caller asked.
function spawnSyncWithShellFallback(tool: string, args: string[], options: SpawnSyncOptionsWithBufferEncoding) {
  const direct = spawnSync(tool, args, hiddenSpawnSyncOptions({ ...options, shell: false }));
  if (process.platform !== "win32" || !direct.error) {
    return direct;
  }
  const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ direct.error as NodeJS.ErrnoException).code;
  if (code === "ENOENT" || code === "EINVAL" || code === "UNKNOWN") {
    return spawnSync(tool, args, hiddenSpawnSyncOptions({ ...options, shell: true }));
  }
  return direct;
}

function normalizeShellPath(target: string): string {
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

function resolveShellExecutable(): string {
  if (process.platform !== "win32") {
    return "sh";
  }

  const candidates = [
    process.env.GIT_BASH,
    process.env.GIT_SHELL,
    process.env.ProgramFiles ? path.join(process.env.ProgramFiles, "Git", "bin", "bash.exe") : undefined,
    process.env["ProgramFiles(x86)"] ? path.join(process.env["ProgramFiles(x86)"], "Git", "bin", "bash.exe") : undefined,
    process.env.SystemRoot ? path.join(process.env.SystemRoot, "System32", "bash.exe") : undefined,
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

  return process.env.SystemRoot ? path.join(process.env.SystemRoot, "System32", "bash.exe") : "bash";
}

export function hiddenBrowserWindowSpawnOptions(): SpawnOptions {
  return {
    stdio: "ignore",
    windowsHide: true,
  };
}

/**
 * Bind (or clear) the active git backend. Clearing leaves no backend, so the
 * next git op fails loud via requireGitBackend. Production installs
 * RealGitBackend; tests install a backend before invoking git.
 */
export function setGitBackend(backend: GitBackend | null): void {
  activeBackend = backend;
}

export function getGitBackend(): GitBackend | null {
  return activeBackend;
}

/**
 * Return the active git backend or fail loud. There is no implicit real-git
 * fallback: production installs RealGitBackend at startup and every test that
 * invokes git installs a backend (MemGitBackend for in-memory, RealGitBackend
 * for real-git suites). A null backend is an initialization bug, never a signal
 * to silently spawn git.
 */
export function requireGitBackend(): GitBackend {
  if (!activeBackend) {
    throw new Error(
      "soda: no git backend is set; the git boundary requires an explicit backend. Install RealGitBackend at startup (production) or a backend in the test before invoking git.",
    );
  }
  return activeBackend;
}

/**
 * A stable, always-empty directory used as core.hooksPath for every git
 * subprocess sd runs itself. Git resolves hooks relative to this path, finds
 * none, and never launches a hook subprocess. This is why sd's own git calls
 * skip the interlock hooks entirely. The block on raw user git is unaffected:
 * a user running `git commit` directly does not carry this override, so their
 * repo-configured interlock hooks still fire. Kept forward-slashed so the git
 * config value is portable on Windows.
 */
let disabledGitHooksDir: string | null = null;
function disabledGitHooksPath(): string {
  if (disabledGitHooksDir === null) {
    disabledGitHooksDir = path.join(os.tmpdir(), "soda-no-git-hooks").replace(/\\/g, "/");
  }
  const dir = disabledGitHooksDir;
  try {
    fs.mkdirSync(dir, { recursive: true });
  } catch {
    /* directory already exists or is otherwise usable */
  }
  // Guarantee the directory is actually empty before every git call. git
  // executes any hook script it finds in core.hooksPath, so a stray file here
  // defeats the whole bypass. This is not hypothetical: `git lfs install` drops
  // post-checkout, post-commit, post-merge, and pre-push hooks into hooks
  // directories, and once those land in this shared temp dir every internal sd
  // git call pays the git-lfs fan-out on each checkout. The directory is
  // soda-owned and must hold no files, so clear anything present. Clearing on
  // each call, not once per process, keeps the guarantee even when pollution is
  // reintroduced between calls; an empty-dir scan is trivial next to a spawn.
  clearDisabledGitHooksDir(dir);
  return dir;
}

/**
 * PRODUCT FS paths that skip a real git spawn still own the empty-hooks
 * invariant: clear the shared soda-no-git-hooks dir on every command entry so a
 * zero-spawn status cannot leave LFS pollution for the next trusted spawn.
 */
export function ensureDisabledGitHooksEmpty(): void {
  disabledGitHooksPath();
}

function clearDisabledGitHooksDir(dir: string): void {
  try {
    for (const entry of fs.readdirSync(dir)) {
      try {
        fs.rmSync(path.join(dir, entry), { recursive: true, force: true });
      } catch {
        /* best effort: a concurrent sd process may have removed it already */
      }
    }
  } catch {
    /* directory not readable; the mkdir above is already best-effort */
  }
}

// Raw user git keeps the managed guards. Trusted soda git points `-c
// core.hooksPath` at the recorded original hooks dir so prior managers run
// in place, except for checkout/merge. Those verbs use the empty hooks dir
// because soda already runs post-checkout/post-merge via runLifecycleHook.
// The path is the provenance record, so no `git config` spawn is needed.
// The git-hooks-path span still records one resolution per trusted git op.
function sodaOwnsLifecycleHook(args: string[]): boolean {
  const verb = gitVerb(args);
  return verb === "checkout" || verb === "merge";
}

function readConfiguredGitHooksPath(cwd: string, args: string[] = []): string | null {
  const perf = getActivePerf();
  perf?.startSpan("git-hooks-path");
  try {
    if (!fs.existsSync(path.join(cwd, ".git"))) {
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

export function resolveRepoHooksPath(cwd: string): string {
  if (!fs.existsSync(path.join(cwd, ".git"))) {
    return path.join(cwd, ".git", "hooks");
  }

  const interlockMeta = readInterlockMeta(repoWorkspaceDir(cwd));
  if (interlockMeta) {
    return interlockMeta.resolvedHooksPath;
  }

  const configuredHooksPath = readConfiguredGitHooksPath(cwd);
  if (configuredHooksPath) {
    return configuredHooksPath;
  }

  return path.join(cwd, ".git", "hooks");
}

/**
 * The `-c` prefix that makes a real git invocation use soda's trusted-git route:
 * raw user git keeps managed guards, while trusted git uses the recorded
 * original hooks path so prior managers run in place. Checkout and merge keep
 * the empty-hooks bypass because soda runs those lifecycle hooks itself.
 */
function sodaGitPlatformArgs(): string[] {
  // Git for Windows requires this per-process override to materialize repository
  // paths beyond the legacy Windows path limit. Do not persist user config.
  return process.platform === "win32" ? ["-c", "core.longpaths=true"] : [];
}

function trustedGitArgs(configuredHooksPath: string | null): string[] {
  const hooksPath = configuredHooksPath ?? disabledGitHooksPath();
  return [
    ...sodaGitPlatformArgs(),
    "-c",
    `core.hooksPath=${hooksPath}`,
    "-c",
    "soda.gitInterlock.allow=true",
  ];
}

function trustedGitPrefix(cwd: string): string[] {
  return trustedGitArgs(readConfiguredGitHooksPath(cwd));
}

function trustedGitEnvFor(configuredHooksPath: string | null, env?: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const resolvedEnv = env ? { ...process.env, ...env } : { ...process.env };
  if (configuredHooksPath) {
    // Managed hook bodies read SODA_GIT_INTERLOCK_ALLOW first so the allow
    // path skips a nested `git config` spawn on every trusted git call.
    resolvedEnv.SODA_GIT_INTERLOCK_ALLOW = "1";
    resolvedEnv.GIT_CONFIG_COUNT = "1";
    resolvedEnv.GIT_CONFIG_KEY_0 = "soda.gitInterlock.allow";
    resolvedEnv.GIT_CONFIG_VALUE_0 = "true";
  }
  return resolvedEnv;
}

let gitSpawnWarn: ((line: string) => void) | null = null;

/**
 * Arm an immediate stderr notice for real git subprocesses. Grits dogfood uses
 * this so remaining RealGitBackend spawns are visible without failing the command.
 * The notice uses the caller argv. The trusted `-c` prefix is an implementation detail.
 */
export function setGitSpawnWarn(write: ((line: string) => void) | null): void {
  gitSpawnWarn = write;
}

function warnGitSpawn(args: readonly string[]): void {
  gitSpawnWarn?.(`soda: git spawn: git ${args.join(" ")}\n`);
}

/**
 * Run one published grits PAL slot synchronously.
 * GitBackend.run is sync and worker_threads is banned outside this seam, so
 * the slot runs in a hidden node child. This is not a git spawn.
 */
export function realGritsSlotRun(
  gritsModuleUrl: string,
  slot: string,
  context: GritsPalContext,
  opts: ProcRunOpts,
): ProcResult {
  const script =
    "const chunks=[];for await (const chunk of process.stdin) chunks.push(chunk);" +
    "const payload=JSON.parse(Buffer.concat(chunks).toString('utf8'));" +
    "const {git}=await import(payload.gritsModuleUrl);" +
    "try{" +
    "const stdout=await git[payload.slot](payload.context);" +
    "process.stdout.write(JSON.stringify({ok:true,stdout}));" +
    "}catch(cause){" +
    "const error=cause instanceof Error ? cause.message : String(cause);" +
    "process.stdout.write(JSON.stringify({ok:false,error}));" +
    "}";
  const r = spawnSync(
    process.execPath,
    ["--input-type=module", "-e", script],
    hiddenSpawnSyncOptions({
      cwd: opts.cwd,
      env: opts.env ? { ...process.env, ...opts.env } : process.env,
      input: Buffer.from(JSON.stringify({ gritsModuleUrl, slot, context }), "utf8"),
      maxBuffer: maxGitBuffer,
    }),
  );
  if (r.error) {
    throw r.error;
  }
  if ((r.status ?? -1) !== 0) {
    throw new Error(r.stderr?.toString("utf8") || `grits slot ${slot} exited ${r.status}`);
  }
  const parsed: unknown = JSON.parse((r.stdout ?? Buffer.alloc(0)).toString("utf8"));
  if (!isObjectOrNull(parsed) || parsed === null) {
    throw new Error(`grits slot ${slot} returned a non-object payload`);
  }
  // SAFETY: JSON.parse of the child payload was checked as a non-null object.
  const record = parsed as { ok?: unknown; stdout?: unknown; error?: unknown };
  if (record.ok !== true) {
    throw new Error(isRuntimeString(record.error) ? record.error : `grits slot ${slot} failed`);
  }
  return {
    status: 0,
    stdout: Buffer.from(isRuntimeString(record.stdout) ? record.stdout : "", "utf8"),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

/** Run git as a real subprocess. This is RealGitBackend's run implementation. */
export function realGitRun(args: string[], opts: ProcRunOpts): ProcResult {
  warnGitSpawn(args);
  const configuredHooksPath = readConfiguredGitHooksPath(opts.cwd, args);
  const r = spawnSync("git", [...trustedGitArgs(configuredHooksPath), ...args], hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: trustedGitEnvFor(configuredHooksPath, opts.env),
    input: opts.stdin,
    maxBuffer: maxGitBuffer,
  }));
  if (r.error) {
    throw r.error;
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

/** Run git as a real subprocess without blocking the Node event loop. */
export async function realGitRunAsync(args: string[], opts: ProcRunOpts): Promise<ProcResult> {
  warnGitSpawn(args);
  const configuredHooksPath = readConfiguredGitHooksPath(opts.cwd, args);
  return new Promise((resolve, reject) => {
    const child = spawn("git", [...trustedGitArgs(configuredHooksPath), ...args], {
      cwd: opts.cwd,
      env: trustedGitEnvFor(configuredHooksPath, opts.env),
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"],
    });
    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];

    child.stdout.on("data", (chunk: Buffer) => {
      stdoutChunks.push(chunk);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      stderrChunks.push(chunk);
    });
    child.on("error", reject);
    child.on("close", (code) => {
      resolve({
        status: code ?? -1,
        stdout: Buffer.concat(stdoutChunks),
        stderr: Buffer.concat(stderrChunks).toString("utf8"),
      });
    });
    if (opts.stdin) {
      child.stdin.end(opts.stdin);
    } else {
      child.stdin.end();
    }
  });
}

/**
 * Run git as a real subprocess and hand stdout to the caller as it arrives.
 * This is RealGitBackend's runStreamAsync implementation. Nothing accumulates
 * stdout here, so a command whose output is hundreds of megabytes costs only
 * the size of one chunk.
 */
export async function realGitRunStreamAsync(
  args: string[],
  opts: ProcRunOpts,
  onChunk: (chunk: Buffer) => void,
): Promise<GitStreamResult> {
  warnGitSpawn(args);
  const configuredHooksPath = readConfiguredGitHooksPath(opts.cwd, args);
  return new Promise((resolve, reject) => {
    const child = spawn("git", [...trustedGitArgs(configuredHooksPath), ...args], {
      cwd: opts.cwd,
      env: trustedGitEnvFor(configuredHooksPath, opts.env),
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"],
    });
    const stderrChunks: Buffer[] = [];
    let failure: unknown;

    child.stdout.on("data", (chunk: Buffer) => {
      // A throw from the consumer must not be swallowed by the stream, or the
      // command would report success over a partially consumed stream.
      if (failure !== undefined) {
        return;
      }
      try {
        onChunk(chunk);
      } catch (err) {
        failure = err;
        child.kill();
      }
    });
    child.stderr.on("data", (chunk: Buffer) => {
      stderrChunks.push(chunk);
    });
    child.on("error", reject);
    child.on("close", (code) => {
      if (failure !== undefined) {
        reject(failure);
        return;
      }
      resolve({
        status: code ?? -1,
        stderr: Buffer.concat(stderrChunks).toString("utf8"),
      });
    });
    if (opts.stdin) {
      child.stdin.end(opts.stdin);
    } else {
      child.stdin.end();
    }
  });
}

/** Run git as a user would, without sd's trusted hook bypass. Contract tests use this for hook behavior. */
export function realUserGitRun(args: string[], opts: ProcRunOpts): ProcResult {
  warnGitSpawn(args);
  const r = spawnSync("git", args, hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: opts.env ? { ...process.env, ...opts.env } : process.env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer,
  }));
  if (r.error) {
    throw r.error;
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

/** Run git through the active backend. Fails loud when no backend is set. */
export function runGitRaw(args: string[], opts: ProcRunOpts): ProcResult {
  const exec = (): ProcResult => requireGitBackend().run(args, opts);

  const perf = getActivePerf();
  if (!perf) {
    return exec();
  }
  const verb = gitVerb(args);
  const seq = gitCallSeq++;
  const pathCount = args.filter((a) => !a.startsWith("-")).length;
  perf.startSpan("git:" + verb, { seq, argv: args, pathCount });
  let result: ProcResult | undefined;
  try {
    result = exec();
    return result;
  } finally {
    perf.endSpan("git:" + verb, { exitCode: result ? result.status : undefined });
  }
}

/** Run git through the active backend without blocking the Node event loop when supported. */
export async function runGitRawAsync(args: string[], opts: ProcRunOpts): Promise<ProcResult> {
  const exec = (): Promise<ProcResult> => {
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
  let result: ProcResult | undefined;
  try {
    result = await exec();
    return result;
  } finally {
    perf.endSpan("git:" + verb, { exitCode: result ? result.status : undefined });
  }
}

/**
 * Run git through the active backend, receiving stdout incrementally. A backend
 * without runStreamAsync (MemoryPal serves git in memory, where there is no
 * stream to consume) degrades to the buffered path and delivers its whole
 * stdout as a single chunk, so callers need only one code path.
 */
export async function runGitStreamAsync(
  args: string[],
  opts: ProcRunOpts,
  onChunk: (chunk: Buffer) => void,
): Promise<GitStreamResult> {
  const exec = async (): Promise<GitStreamResult> => {
    const backend = requireGitBackend();
    if (backend.runStreamAsync) {
      return backend.runStreamAsync(args, opts, onChunk);
    }
    const result = backend.runAsync ? await backend.runAsync(args, opts) : backend.run(args, opts);
    if (result.stdout.length > 0) {
      onChunk(result.stdout);
    }
    return { status: result.status, stderr: result.stderr };
  };

  const perf = getActivePerf();
  if (!perf) {
    return exec();
  }
  const verb = gitVerb(args);
  const seq = gitCallSeq++;
  const pathCount = args.filter((a) => !a.startsWith("-")).length;
  perf.startSpan("git:" + verb, { seq, argv: args, pathCount });
  let result: GitStreamResult | undefined;
  try {
    result = await exec();
    return result;
  } finally {
    perf.endSpan("git:" + verb, { exitCode: result ? result.status : undefined });
  }
}

/** Named: initialize a git repository at repoRoot. Backend serves it, else real git. */
export function initRepository(repoRoot: string, opts: ProcRunOpts = { cwd: repoRoot }): CommandResult {
  const backend = requireGitBackend();
  if (backend.init) {
    return backend.init(repoRoot, opts);
  }
  const root = path.resolve(repoRoot);
  if (fs.existsSync(root) && fs.statSync(root).isDirectory() && fs.existsSync(path.join(root, ".git"))) {
    return { status: 0, stdout: "", stderr: "" };
  }
  warnGitSpawn(["init", "--initial-branch=main"]);
  return commandResult(spawnSync("git", [...sodaGitPlatformArgs(), "init", "--initial-branch=main"], hiddenSpawnSyncOptions({
    cwd: root,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer,
  })));
}

/** Named: clone repoUrl into targetPath. Backend serves it, else real git. */
export function cloneRepository(repoUrl: string, targetPath: string, opts: ProcRunOpts): CommandResult {
  const backend = requireGitBackend();
  if (backend.clone) {
    return backend.clone(repoUrl, targetPath, opts);
  }
  warnGitSpawn(["clone", repoUrl, targetPath]);
  return commandResult(spawnSync("git", [...sodaGitPlatformArgs(), "clone", repoUrl, targetPath], hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: maxGitBuffer,
  })));
}

/** Named: connect repoRoot to repoUrl as origin. Backend serves it, else real git. */
export function connectRepository(repoUrl: string, repoRoot: string, opts: ProcRunOpts = { cwd: repoRoot }): CommandResult {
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
    maxBuffer: maxGitBuffer,
  }));
  let result: ReturnType<typeof spawnSync>;
  if ((check.status ?? -1) === 0) {
    warnGitSpawn(["remote", "set-url", "origin", repoUrl]);
    result = spawnSync("git", [...trustedGitPrefix(repoRoot), "remote", "set-url", "origin", repoUrl], hiddenSpawnSyncOptions({
      cwd: repoRoot,
      env,
      input: opts.stdin,
      maxBuffer: maxGitBuffer,
    }));
  } else {
    warnGitSpawn(["remote", "add", "origin", repoUrl]);
    result = spawnSync("git", [...trustedGitPrefix(repoRoot), "remote", "add", "origin", repoUrl], hiddenSpawnSyncOptions({
      cwd: repoRoot,
      env,
      input: opts.stdin,
      maxBuffer: maxGitBuffer,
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
    maxBuffer: maxGitBuffer,
  })));
}

/** Named: pull the install dir fast-forward. Backend serves it, else real git. */
export function selfUpdate(repoRoot: string): CommandResult {
  const backend = requireGitBackend();
  if (backend.selfUpdate) {
    return backend.selfUpdate(repoRoot);
  }
  warnGitSpawn(["pull", "--ff-only"]);
  const r = spawnSync(
    "git",
    [...sodaGitPlatformArgs(), "pull", "--ff-only"],
    hiddenSpawnSyncOptions({ cwd: repoRoot, maxBuffer: maxGitBuffer }),
  );
  return commandResult(r);
}

/** Named: install deps and build. Backend serves it, else real npm. */
export function selfBuild(repoRoot: string): CommandResult {
  const backend = requireGitBackend();
  if (backend.selfBuild) {
    return backend.selfBuild(repoRoot);
  }
  const install = spawnSync("npm", ["install", "--no-audit", "--no-fund"], hiddenSpawnSyncOptions({ cwd: repoRoot, shell: process.platform === "win32", maxBuffer: maxGitBuffer }));
  if ((install.status ?? -1) !== 0) {
    return commandResult(install);
  }
  return commandResult(spawnSync("npm", ["run", "build"], hiddenSpawnSyncOptions({ cwd: repoRoot, shell: process.platform === "win32", maxBuffer: maxGitBuffer })));
}

function commandResult(r: ReturnType<typeof spawnSync>): CommandResult {
  return {
    status: r.status ?? -1,
    stdout: (r.stdout ?? Buffer.alloc(0)).toString("utf8"),
    stderr: (r.stderr ?? Buffer.alloc(0)).toString("utf8"),
  };
}

export function launchDetachedVdiffWorker(
  command: string,
  args: string[],
  readyChannel?: DetachedVdiffReadyChannel,
): DetachedVdiffWorkerLaunch {
  const stdio = readyChannel ? ["ignore", "ignore", "ignore", "pipe"] : ["ignore", "ignore", "ignore", "ignore"];
  const child = spawn(command, args, /* SAFETY: asserted as SpawnOptions. */ {
    ...hiddenBrowserWindowSpawnOptions(),
    stdio,
    detached: true,
    windowsHide: true,
  } as SpawnOptions);
  if (readyChannel && child.stdio[3]) {
    const readyPipe = /* SAFETY: asserted as DetachedVdiffReadyPipe. */ child.stdio[3] as DetachedVdiffReadyPipe;
    readyPipe.on("data", <TUnparsed>(chunk: TUnparsed) => {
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
    return { ok: true, pid: child.pid ?? undefined, closeReadyChannel: () => readyPipe.destroy() };
  }
  child.unref();
  return { ok: true, pid: child.pid ?? undefined };
}

export function terminateDetachedVdiffWorker(pid: number | undefined): boolean {
  if (!isRuntimeNumber(pid)) {
    return false;
  }
  try {
    return process.kill(pid);
  } catch {
    return false;
  }
}

/** Named: open the vdiff browser window for url. Backend serves it, else real. */
export function launchBrowserWindow(command: string, args: string[]): WindowLaunch {
  const backend = requireGitBackend();
  if (backend.launchWindow) {
    return backend.launchWindow(args[args.length - 1] ?? "");
  }
  const child = spawn(command, args, hiddenBrowserWindowSpawnOptions());
  child.unref();
  return { ok: true, pid: child.pid };
}

/** Named: run npm with args. Backend serves it, else real npm. */
export function runNpm(args: string[], cwd: string): CommandResult {
  const backend = requireGitBackend();
  if (backend.selfBuild) {
    return backend.selfBuild(cwd);
  }
  return commandResult(
    spawnSync("npm", args, hiddenSpawnSyncOptions({ cwd, shell: process.platform === "win32", maxBuffer: maxGitBuffer })),
  );
}

/** Named: run a package manager install/build. Backend serves it, else real subprocess. */
export function runSetup(tool: SetupTool, args: string[], cwd: string, timeoutMs = 600000): CommandResult {
  const backend = requireGitBackend();
  if (backend.runSetup) {
    return backend.runSetup(tool, args, cwd);
  }
  // Capture output rather than inheriting: soda's stdout carries the JSON
  // envelope, so package-manager logs must never bleed into it. The captured
  // stderr is surfaced in the failure record instead.
  const r = spawnSync(tool, args, hiddenSpawnSyncOptions({
    cwd,
    shell: process.platform === "win32",
    timeout: timeoutMs,
    maxBuffer: maxGitBuffer,
  }));
  if (r.error) {
    const timedOut = (/* SAFETY: asserted as NodeJS.ErrnoException. */ r.error as NodeJS.ErrnoException).code === "ETIMEDOUT" || r.signal === "SIGTERM";
    return { status: timedOut ? 124 : -1, stdout: "", stderr: r.error.message };
  }
  return commandResult(r);
}

/**
 * Named: run an arbitrary user-configured check command (e.g. a test runner) in
 * a worktree, capturing output. Unlike runSetup the tool is not restricted to a
 * package manager, so an explicit sidequest.finishCheck command can run. Backend
 * serves it in-process when bound, else it spawns for real. Returns status 124
 * on timeout and -1 when the process could not be spawned.
 */
export function runCheck(tool: string, args: string[], cwd: string, timeoutMs = 600000, env?: NodeJS.ProcessEnv): CommandResult {
  const backend = requireGitBackend();
  if (backend.runCheck) {
    return backend.runCheck(tool, args, cwd, timeoutMs, env);
  }
  return realRunCheck(tool, args, cwd, timeoutMs, env);
}

export function realRunCheck(tool: string, args: string[], cwd: string, timeoutMs = 600000, env?: NodeJS.ProcessEnv): CommandResult {
  const r = spawnSyncWithShellFallback(tool, args, {
    cwd,
    env,
    timeout: timeoutMs,
    maxBuffer: maxGitBuffer,
  });
  if (r.error) {
    const timedOut = (/* SAFETY: asserted as NodeJS.ErrnoException. */ r.error as NodeJS.ErrnoException).code === "ETIMEDOUT" || r.signal === "SIGTERM";
    return { status: timedOut ? 124 : -1, stdout: "", stderr: r.error.message };
  }
  return commandResult(r);
}
