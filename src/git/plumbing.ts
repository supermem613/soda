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
  // When encoding is "buffer", Node tries Buffer.from(input, encoding) on
  // string input, which throws "Unknown encoding: buffer". Convert strings
  // to a Buffer ourselves so callers can pass either.
  const stdin =
    typeof opts.stdin === "string" ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const spawnOpts: SpawnSyncOptions = {
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    input: stdin,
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
 *
 * Use this only for synthetic content that is already in Git's stored form. For
 * worktree bytes destined for a real repo path, use hashObjectForPath instead.
 */
export function hashObjectStdin(content: Buffer, cwd: string): string {
  const r = gitBuf(["hash-object", "-w", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

function assertRepoRelativePath(repoRelPath: string): void {
  if (
    repoRelPath === "" ||
    path.isAbsolute(repoRelPath) ||
    repoRelPath.includes("\\") ||
    repoRelPath.includes("\0")
  ) {
    throw new Error(`invalid repo-relative git path: ${JSON.stringify(repoRelPath)}`);
  }
}

export function hashObjectForPath(content: Buffer, cwd: string, repoRelPath: string): string {
  assertRepoRelativePath(repoRelPath);
  const r = gitBuf(["hash-object", "-w", `--path=${repoRelPath}`, "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed for ${repoRelPath}: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

/**
 * git hash-object --stdin → blob sha WITHOUT writing the object. Uses the
 * repo's configured object format (sha1 or sha256), so the result is byte
 * identical to `git hash-object` and to blob ids git reports. Pure compute:
 * safe for read-only commands that must not mutate the object store.
 */
export function hashObjectNoWrite(content: Buffer, cwd: string): string {
  const r = gitBuf(["hash-object", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

export function hashObjectForPathNoWrite(content: Buffer, cwd: string, repoRelPath: string): string {
  assertRepoRelativePath(repoRelPath);
  const r = gitBuf(["hash-object", `--path=${repoRelPath}`, "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed for ${repoRelPath}: ${r.stderr}`);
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
 * Resolve any git rev expression to a full commit sha, or null when it does
 * not name an existing commit. Unlike revParse, this peels to a commit and
 * verifies existence, so a non-null result is a valid submitted-changelist
 * identity. Accepts a full sha, any unambiguous short sha, a branch, a tag,
 * or expressions like HEAD~3. Callers must never persist or print a short
 * sha; resolve to the full sha returned here and use that.
 */
export function resolveCommit(rev: string, cwd: string): string | null {
  const r = git(["rev-parse", "--verify", "--quiet", `${rev}^{commit}`], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const sha = r.stdout.trim();
  return sha || null;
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
 * Batched form of `lookupBlobAt`. Resolves many `<ref>:<path>` lookups in a
 * single `git cat-file --batch-check` spawn. Returns a map from input path
 * to blob OID, or null when the path is not a blob at that ref (missing, or
 * a tree). De-duplicates input. Returns an empty map when paths is empty.
 *
 * Hot path: auto-discovery calls this once per command with every path that
 * git status flagged. Avoids the previous O(N) `ls-tree` spawn-per-file cost
 * that made `sd opened` measurably slow on dirty workspaces.
 *
 * Paths containing newline bytes are silently dropped because the
 * `cat-file --batch-check` protocol is line-delimited.
 */
export function lookupBlobsAtBatch(
  ref: string,
  paths: string[],
  cwd: string,
): Map<string, string | null> {
  const out = new Map<string, string | null>();
  if (paths.length === 0) {
    return out;
  }
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const p of paths) {
    if (p.includes("\n") || p.includes("\r")) {
      continue;
    }
    if (seen.has(p)) {
      continue;
    }
    seen.add(p);
    unique.push(p);
  }
  if (unique.length === 0) {
    return out;
  }
  const stdin = unique.map((p) => `${ref}:${p}`).join("\n") + "\n";
  const r = git(["cat-file", "--batch-check"], { cwd, stdin });
  if (r.status !== 0) {
    for (const p of unique) {
      out.set(p, null);
    }
    return out;
  }
  const lines = r.stdout.split("\n");
  for (let i = 0; i < unique.length; i += 1) {
    const line = lines[i] ?? "";
    const m = line.match(/^([0-9a-f]{40,64}) blob\b/);
    out.set(unique[i], m ? m[1] : null);
  }
  return out;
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
 * git rev-list <ref> --count → number of commits reachable from ref. Used to
 * report how far a branch is ahead of an upstream that does not exist yet,
 * where every local commit is unpublished.
 */
export function countCommits(ref: string, cwd: string): number {
  const r = git(["rev-list", ref, "--count"], { cwd });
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
