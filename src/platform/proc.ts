// Process facet: the single indirection every git invocation and direct .git
// ref read flows through. In production the active backend is null, so git runs
// as a real subprocess and HEAD/ref reads use the filesystem exactly as before
// (zero behavior change, zero added latency). MemoryPal binds an in-memory
// backend here so the same calls are served without spawning git.

import { spawnSync } from "node:child_process";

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

/** Backend that can serve git argv and answer the .git ref reads head.ts makes. */
export interface GitBackend {
  run(args: string[], opts: ProcRunOpts): ProcResult;
  readHead(repoRoot: string): { sha: string | null; ref: string | null };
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
