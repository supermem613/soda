// Process facet: the single indirection every git invocation and direct .git
// ref read flows through. In production the active backend is null, so git runs
// as a real subprocess and HEAD/ref reads use the filesystem exactly as before
// (zero behavior change, zero added latency). MemoryPal binds an in-memory
// backend here so the same calls are served without spawning git.

import { spawnSync, spawn, type ChildProcess } from "node:child_process";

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
  /** Self-update: pull the install dir fast-forward. Optional; defaults real. */
  selfUpdate?(repoRoot: string): CommandResult;
  /** Self-update: install deps + build. Optional; defaults real. */
  selfBuild?(repoRoot: string): CommandResult;
  /** Open a vdiff browser window for url. Optional; defaults real. */
  launchWindow?(url: string): WindowLaunch;
}

const MAX_GIT_BUFFER = 256 * 1024 * 1024;

let activeBackend: GitBackend | null = null;

/** Bind (or clear) the active git backend. Null restores real-subprocess git. */
export function setGitBackend(backend: GitBackend | null): void {
  activeBackend = backend;
}

export function getGitBackend(): GitBackend | null {
  return activeBackend;
}

/** Run git, via the active backend when bound, else as a real subprocess. */
export function runGitRaw(args: string[], opts: ProcRunOpts): ProcResult {
  if (activeBackend) {
    return activeBackend.run(args, opts);
  }
  const r = spawnSync("git", args, {
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: MAX_GIT_BUFFER,
    // Detached/headless parents (e.g. the background sd vdiff worker) have no
    // console, so each git child would otherwise flash its own console window on
    // Windows. Hide it.
    windowsHide: true,
  });
  if (r.error) {
    throw r.error;
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

/** Named: pull the install dir fast-forward. Backend serves it, else real git. */
export function selfUpdate(repoRoot: string): CommandResult {
  if (activeBackend?.selfUpdate) {
    return activeBackend.selfUpdate(repoRoot);
  }
  const r = spawnSync("git", ["pull", "--ff-only"], { cwd: repoRoot, maxBuffer: MAX_GIT_BUFFER, windowsHide: true });
  return commandResult(r);
}

/** Named: install deps and build. Backend serves it, else real npm. */
export function selfBuild(repoRoot: string): CommandResult {
  if (activeBackend?.selfBuild) {
    return activeBackend.selfBuild(repoRoot);
  }
  const install = spawnSync("npm", ["install", "--no-audit", "--no-fund"], { cwd: repoRoot, shell: process.platform === "win32", maxBuffer: MAX_GIT_BUFFER, windowsHide: true });
  if ((install.status ?? -1) !== 0) {
    return commandResult(install);
  }
  return commandResult(spawnSync("npm", ["run", "build"], { cwd: repoRoot, shell: process.platform === "win32", maxBuffer: MAX_GIT_BUFFER, windowsHide: true }));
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
  const child = spawn(command, args, { stdio: "ignore" });
  child.unref();
  return { ok: true, pid: child.pid };
}

/** Named: run npm with args. Backend serves it, else real npm. */
export function runNpm(args: string[], cwd: string): CommandResult {
  if (activeBackend?.selfBuild) {
    return activeBackend.selfBuild(cwd);
  }
  return commandResult(
    spawnSync("npm", args, { cwd, shell: process.platform === "win32", maxBuffer: MAX_GIT_BUFFER, windowsHide: true }),
  );
}

/**
 * Named: re-spawn a detached background process and return the child so the
 * caller can read its startup handshake. The single subprocess seam (this file)
 * owns every spawn; `sd vdiff` uses this to run its serving worker in the
 * background and hand the terminal back. stdout/stderr are piped for the
 * handshake; stdin is ignored.
 */
export function spawnDetached(command: string, args: string[]): ChildProcess {
  return spawn(command, args, {
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
}