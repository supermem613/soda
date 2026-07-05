// Process facet: the single indirection every git invocation and direct .git
// ref read flows through. In production the active backend is null, so git runs
// as a real subprocess and HEAD/ref reads use the filesystem exactly as before
// (zero behavior change, zero added latency). MemoryPal binds an in-memory
// backend here so the same calls are served without spawning git.

import { spawnSync, spawn, type SpawnOptions, type SpawnSyncOptionsWithBufferEncoding } from "node:child_process";
import { fs } from "./hostFs.js";
import os from "node:os";
import path from "node:path";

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

export interface CommandResult {
  status: number;
  stdout: string;
  stderr: string;
}

export interface WindowLaunch {
  ok: boolean;
  launcher?: string;
  pid?: number;
  error?: string;
}

/**
 * The platform boundary. Every process/git/system interaction soda performs
 * flows through one of these NAMED operations. There is deliberately no generic
 * spawn: a new capability is a new named method, never an open-ended escape. In
 * production the backend is null and each op runs for real; MemoryPal binds a
 * backend that serves them in-process.
 */
export interface GitBackend {
  run(args: string[], opts: ProcRunOpts): ProcResult;
  readHead(repoRoot: string): { sha: string | null; ref: string | null };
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
  /** Open a vdiff browser window for url. Optional; defaults real. */
  launchWindow?(url: string): WindowLaunch;
}

const MAX_GIT_BUFFER = 256 * 1024 * 1024;

let activeBackend: GitBackend | null = null;

// Windows process launches can flash console windows unless hidden explicitly.
// Keep every subprocess behind this guarded seam.
export function hiddenSpawnSyncOptions(options: SpawnSyncOptionsWithBufferEncoding): SpawnSyncOptionsWithBufferEncoding {
  return {
    ...options,
    windowsHide: true,
  };
}

export function hiddenBrowserWindowSpawnOptions(): SpawnOptions {
  return {
    stdio: "ignore",
    windowsHide: true,
  };
}

/** Bind (or clear) the active git backend. Null restores real-subprocess git. */
export function setGitBackend(backend: GitBackend | null): void {
  activeBackend = backend;
}

export function getGitBackend(): GitBackend | null {
  return activeBackend;
}

// sd's own git invocations are trusted: they always bypass the sd git-interlock.
// The interlock hooks are POSIX shell scripts, so on Windows git must launch a
// sh.exe subprocess to run them on every ref transaction even though they exit 0
// immediately for allow=true. That launch costs ~1-2s per update-ref, which
// dominated submit wall time. Pointing core.hooksPath at an empty directory
// means git finds no hook files and launches nothing. allow=true is retained so
// the behavior is correct even if a git build ignores an empty hooks dir.
let cachedNoHooksDir: string | null = null;
function noHooksDir(): string {
  if (cachedNoHooksDir === null) {
    const dir = path.join(os.tmpdir(), "sd-no-hooks");
    fs.mkdirSync(dir, { recursive: true });
    // Forward slashes only. git config treats backslashes in a value as escape
    // sequences, so a Windows path must be normalized before it reaches `-c`.
    cachedNoHooksDir = dir.replace(/\\/g, "/");
  }
  return cachedNoHooksDir;
}

/**
 * The `-c` config prefix every trusted sd git subprocess carries. It disarms
 * the sd git-interlock two ways: allow=true short-circuits the hook logic, and
 * an empty core.hooksPath stops git from launching the hook process at all.
 */
export function trustedGitConfigArgs(): string[] {
  return ["-c", "soda.gitInterlock.allow=true", "-c", `core.hooksPath=${noHooksDir()}`];
}

/** Run git, via the active backend when bound, else as a real subprocess. */
export function runGitRaw(args: string[], opts: ProcRunOpts): ProcResult {
  if (activeBackend) {
    return activeBackend.run(args, opts);
  }
  const r = spawnSync("git", [...trustedGitConfigArgs(), ...args], hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: opts.env ? { ...process.env, ...opts.env } : process.env,
    input: opts.stdin,
    maxBuffer: MAX_GIT_BUFFER,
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

/** Named: initialize a git repository at repoRoot. Backend serves it, else real git. */
export function initRepository(repoRoot: string, opts: ProcRunOpts = { cwd: repoRoot }): CommandResult {
  if (activeBackend?.init) {
    return activeBackend.init(repoRoot, opts);
  }
  const root = path.resolve(repoRoot);
  const gitDir = path.join(path.dirname(root), `.${path.basename(root)}.git`);
  if (fs.existsSync(root) && fs.statSync(root).isDirectory() && fs.existsSync(path.join(root, ".git"))) {
    return { status: 0, stdout: "", stderr: "" };
  }
  if (fs.existsSync(root) && fs.statSync(root).isDirectory() && fs.readdirSync(root).length > 0) {
    const parent = path.dirname(root);
    fs.mkdirSync(parent, { recursive: true });
    fs.mkdirSync(gitDir, { recursive: true });
    const result = spawnSync("git", ["init", "--separate-git-dir", gitDir, root], hiddenSpawnSyncOptions({
      cwd: root,
      env: opts.env ?? process.env,
      input: opts.stdin,
      maxBuffer: MAX_GIT_BUFFER,
    }));
    return commandResult(result);
  }
  return commandResult(spawnSync("git", ["init", "--initial-branch=main"], hiddenSpawnSyncOptions({
    cwd: root,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: MAX_GIT_BUFFER,
  })));
}

/** Named: clone repoUrl into targetPath. Backend serves it, else real git. */
export function cloneRepository(repoUrl: string, targetPath: string, opts: ProcRunOpts): CommandResult {
  if (activeBackend?.clone) {
    return activeBackend.clone(repoUrl, targetPath, opts);
  }
  return commandResult(spawnSync("git", ["clone", repoUrl, targetPath], hiddenSpawnSyncOptions({
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: MAX_GIT_BUFFER,
  })));
}

/** Named: connect repoRoot to repoUrl as origin. Backend serves it, else real git. */
export function connectRepository(repoUrl: string, repoRoot: string, opts: ProcRunOpts = { cwd: repoRoot }): CommandResult {
  if (activeBackend?.connect) {
    return activeBackend.connect(repoUrl, repoRoot, opts);
  }

  const env = opts.env ?? process.env;
  const check = spawnSync("git", ["remote", "get-url", "origin"], hiddenSpawnSyncOptions({
    cwd: repoRoot,
    env,
    input: opts.stdin,
    maxBuffer: MAX_GIT_BUFFER,
  }));
  let result: ReturnType<typeof spawnSync>;
  if ((check.status ?? -1) === 0) {
    result = spawnSync("git", ["remote", "set-url", "origin", repoUrl], hiddenSpawnSyncOptions({
      cwd: repoRoot,
      env,
      input: opts.stdin,
      maxBuffer: MAX_GIT_BUFFER,
    }));
  } else {
    result = spawnSync("git", ["remote", "add", "origin", repoUrl], hiddenSpawnSyncOptions({
      cwd: repoRoot,
      env,
      input: opts.stdin,
      maxBuffer: MAX_GIT_BUFFER,
    }));
  }
  if ((result.status ?? -1) !== 0) {
    return commandResult(result);
  }
  return commandResult(spawnSync("git", ["fetch", "origin"], hiddenSpawnSyncOptions({
    cwd: repoRoot,
    env,
    input: opts.stdin,
    maxBuffer: MAX_GIT_BUFFER,
  })));
}

/** Named: pull the install dir fast-forward. Backend serves it, else real git. */
export function selfUpdate(repoRoot: string): CommandResult {
  if (activeBackend?.selfUpdate) {
    return activeBackend.selfUpdate(repoRoot);
  }
  const r = spawnSync("git", ["pull", "--ff-only"], hiddenSpawnSyncOptions({ cwd: repoRoot, maxBuffer: MAX_GIT_BUFFER }));
  return commandResult(r);
}

/** Named: install deps and build. Backend serves it, else real npm. */
export function selfBuild(repoRoot: string): CommandResult {
  if (activeBackend?.selfBuild) {
    return activeBackend.selfBuild(repoRoot);
  }
  const install = spawnSync("npm", ["install", "--no-audit", "--no-fund"], hiddenSpawnSyncOptions({ cwd: repoRoot, shell: process.platform === "win32", maxBuffer: MAX_GIT_BUFFER }));
  if ((install.status ?? -1) !== 0) {
    return commandResult(install);
  }
  return commandResult(spawnSync("npm", ["run", "build"], hiddenSpawnSyncOptions({ cwd: repoRoot, shell: process.platform === "win32", maxBuffer: MAX_GIT_BUFFER })));
}

function commandResult(r: ReturnType<typeof spawnSync>): CommandResult {
  return {
    status: r.status ?? -1,
    stdout: (r.stdout ?? Buffer.alloc(0)).toString("utf8"),
    stderr: (r.stderr ?? Buffer.alloc(0)).toString("utf8"),
  };
}

/** Named: open the vdiff browser window for url. Backend serves it, else real. */
export function launchBrowserWindow(command: string, args: string[]): WindowLaunch {
  if (activeBackend?.launchWindow) {
    return activeBackend.launchWindow(args[args.length - 1] ?? "");
  }
  const child = spawn(command, args, hiddenBrowserWindowSpawnOptions());
  child.unref();
  return { ok: true, pid: child.pid };
}

/** Named: run npm with args. Backend serves it, else real npm. */
export function runNpm(args: string[], cwd: string): CommandResult {
  if (activeBackend?.selfBuild) {
    return activeBackend.selfBuild(cwd);
  }
  return commandResult(
    spawnSync("npm", args, hiddenSpawnSyncOptions({ cwd, shell: process.platform === "win32", maxBuffer: MAX_GIT_BUFFER })),
  );
}

/** Named: run a package manager install/build. Backend serves it, else real subprocess. */
export function runSetup(tool: SetupTool, args: string[], cwd: string, timeoutMs = 600000): CommandResult {
  if (activeBackend?.runSetup) {
    return activeBackend.runSetup(tool, args, cwd);
  }
  // Capture output rather than inheriting: soda's stdout carries the JSON
  // envelope, so package-manager logs must never bleed into it. The captured
  // stderr is surfaced in the failure record instead.
  const r = spawnSync(tool, args, hiddenSpawnSyncOptions({
    cwd,
    shell: process.platform === "win32",
    timeout: timeoutMs,
    maxBuffer: MAX_GIT_BUFFER,
  }));
  if (r.error) {
    const timedOut = (r.error as NodeJS.ErrnoException).code === "ETIMEDOUT" || r.signal === "SIGTERM";
    return { status: timedOut ? 124 : -1, stdout: "", stderr: r.error.message };
  }
  return commandResult(r);
}
