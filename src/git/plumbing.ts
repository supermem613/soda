import { spawnSync, type SpawnSyncOptions } from "node:child_process";
import path from "node:path";

/**
 * Thin wrapper around `git` plumbing. We avoid simple-git for these hot calls
 * because (a) plumbing commands are dirt-simple, (b) we sometimes pipe binary
 * to stdin (hash-object), and (c) we sometimes need a custom GIT_INDEX_FILE.
 *
 * Each call here is one short-lived `git` subprocess. The D8 lazy reconcile
 * path avoids this by reading .git/HEAD via fs (see git/head.ts). All other
 * commands accept one or two git spawns per invocation as the budget.
 */

export interface GitResult {
  status: number;
  stdout: string;
  stderr: string;
}

export interface GitRunOptions {
  cwd: string;
  stdin?: string | Buffer;
  env?: NodeJS.ProcessEnv;
}

export function git(args: string[], opts: GitRunOptions): GitResult {
  const spawnOpts: SpawnSyncOptions = {
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: opts.stdin,
    encoding: "buffer",
    maxBuffer: 256 * 1024 * 1024,
  };
  const r = spawnSync("git", args, spawnOpts);
  if (r.error) {
    throw r.error;
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout?.toString("utf8") ?? "",
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

export function gitBuf(args: string[], opts: GitRunOptions): { status: number; stdout: Buffer; stderr: string } {
  const r = spawnSync("git", args, {
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: opts.stdin,
    maxBuffer: 256 * 1024 * 1024,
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

/**
 * git hash-object -w --stdin → blob sha. Writes blob to user's git object
 * store. (Note: per I2 this is allowed as a "normal git operation". The blob
 * becomes reachable only when we wire it into a tree → commit → ref update.)
 */
export function hashObjectStdin(content: Buffer, cwd: string): string {
  const r = gitBuf(["hash-object", "-w", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

/**
 * Read blob content by sha from the user's git store.
 */
export function catBlob(sha: string, cwd: string): Buffer {
  const r = gitBuf(["cat-file", "blob", sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file failed for ${sha}: ${r.stderr}`);
  }
  return r.stdout;
}

/**
 * Resolve a ref (any rev-parse expression) to a SHA. Returns null on failure.
 */
export function revParse(rev: string, cwd: string): string | null {
  const r = git(["rev-parse", rev], { cwd });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim();
}

/**
 * Return the OID of the file at depot path under the given commit. Uses
 * `git ls-tree -r <ref> -- <path>` which is one cheap spawn.
 */
export function lookupBlobAt(ref: string, repoRelPath: string, cwd: string): string | null {
  const r = git(["ls-tree", "-r", ref, "--", repoRelPath], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const line = r.stdout.trim().split("\n")[0];
  if (!line) {
    return null;
  }
  const m = line.match(/^\d+\s+blob\s+([0-9a-f]{40,64})\s+/);
  return m ? m[1] : null;
}

/**
 * git rev-list <a>..<b> --count → number of commits b ahead of a.
 */
export function revListCount(from: string, to: string, cwd: string): number {
  const r = git(["rev-list", `${from}..${to}`, "--count"], { cwd });
  if (r.status !== 0) {
    return 0;
  }
  return parseInt(r.stdout.trim(), 10) || 0;
}

/**
 * Determine if `ancestor` is an ancestor of `descendant`.
 */
export function isAncestor(ancestor: string, descendant: string, cwd: string): boolean {
  const r = git(["merge-base", "--is-ancestor", ancestor, descendant], { cwd });
  return r.status === 0;
}

/**
 * SHA of the first commit on the current branch (root commit). Used as a
 * stable identity for path-move detection.
 */
export function firstCommit(cwd: string): string | null {
  const r = git(["rev-list", "--max-parents=0", "HEAD"], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const lines = r.stdout.trim().split(/\r?\n/).filter(Boolean);
  return lines[lines.length - 1] ?? null;
}

export function originUrl(cwd: string): string | null {
  const r = git(["config", "--get", "remote.origin.url"], { cwd });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}

export function relRepoPath(absPath: string, repoRoot: string): string {
  return path.relative(repoRoot, absPath).split("\\").join("/");
}
