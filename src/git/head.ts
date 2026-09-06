import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { requireGitBackend } from "../platform/proc.js";

/**
 * Parse `.git/HEAD` directly without spawning git. This is the hot path for
 * D8 reconciliation; must stay sub-millisecond on warm cache.
 * Returns the current commit SHA, or null if HEAD is detached and unborn
 * (fresh repo with no commits).
 *
 * Production runs read HEAD/ref state from the active backend. MemoryPal-owned
 * repos do the same. Synthetic fixtures that MemoryPal does not own read from
 * disk so parser tests can exercise loose, packed, detached, and linked
 * worktree layouts under MemoryPal.
 */
type ReadHeadDirectResultContract = { sha: string | null; ref: string | null; gitDir: string };
export function readHeadDirect(repoRoot: string): ReadHeadDirectResultContract {
  const gitDir = resolveGitDir(repoRoot);
  const backend = requireGitBackend();
  const ownsRepo = backend.hasRepo?.(repoRoot);
  if (ownsRepo === false) {
    const { sha, ref } = readHeadShaRef(repoRoot);
    return { sha, ref, gitDir };
  }
  const { sha, ref } = backend.readHead(repoRoot);
  return { sha, ref, gitDir };
}

/**
 * Read HEAD sha/ref straight off disk without spawning git. This is
 * RealGitBackend's readHead implementation and the production hot path.
 * Returns the current commit SHA, or null if HEAD is detached and unborn.
 */
type ReadHeadShaRefResultContract = { sha: string | null; ref: string | null };
export function readHeadShaRef(repoRoot: string): ReadHeadShaRefResultContract {
  const gitDir = resolveGitDir(repoRoot);
  const headFile = path.join(gitDir, "HEAD");
  const head = fs.readFileSync(headFile, "utf8").trim();

  if (head.startsWith("ref: ")) {
    const ref = head.substring(5).trim();
    const sha = resolveRefDirect(gitDir, ref) ?? resolveCommonRefDirect(gitDir, ref);
    return { sha, ref };
  }
  // Detached HEAD: file contains a SHA directly.
  return { sha: head || null, ref: null };
}

/**
 * Resolve the git dir for a repo root. Handles linked worktrees where
 * `<repoRoot>/.git` is a file containing `gitdir: <path-to-worktree-git-dir>`.
 */
export function resolveGitDir(repoRoot: string): string {
  const dotGit = path.join(repoRoot, ".git");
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
  return path.isAbsolute(gd) ? gd : path.resolve(repoRoot, gd);
}

/**
 * Resolve a ref like `refs/heads/main` directly via fs. Falls back to
 * packed-refs if the loose ref file doesn't exist. Returns null for unborn
 * branches (HEAD points at a ref that has no commits yet).
 */
export function resolveRefDirect(gitDir: string, ref: string): string | null {
  const loose = path.join(gitDir, ...ref.split("/"));
  if (fs.existsSync(loose)) {
    return fs.readFileSync(loose, "utf8").trim();
  }
  const packed = path.join(gitDir, "packed-refs");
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

function resolveCommonRefDirect(gitDir: string, ref: string): string | null {
  const commonDirFile = path.join(gitDir, "commondir");
  if (!fs.existsSync(commonDirFile)) {
    return null;
  }
  const commonDir = fs.readFileSync(commonDirFile, "utf8").trim();
  const commonGitDir = path.isAbsolute(commonDir) ? commonDir : path.resolve(gitDir, commonDir);
  if (commonGitDir === gitDir) {
    return null;
  }
  return resolveRefDirect(commonGitDir, ref);
}

const SHA_HEX = /^[0-9a-f]{40,64}$/;

/**
 * Resolve a fully-qualified ref such as `refs/heads/main` or
 * `refs/sd/streams/<name>` to its commit SHA directly via fs: loose ref, then
 * packed-refs, then the linked-worktree common git dir. Returns null when the
 * ref is missing or does not resolve to a bare SHA. A symbolic or otherwise
 * non-SHA result returns null so callers fall back to `git rev-parse` and keep
 * exact git semantics.
 */
export function resolveRefViaFs(repoRoot: string, ref: string): string | null {
  const gitDir = resolveGitDir(repoRoot);
  const sha = resolveRefDirect(gitDir, ref) ?? resolveCommonRefDirect(gitDir, ref);
  return sha && SHA_HEX.test(sha) ? sha : null;
}

/**
 * Determine the worktree name. Main worktree returns "main". Linked
 * worktrees return their dir name under `<main>/.git/worktrees/<wt>/`.
 */
export function worktreeName(repoRoot: string): string {
  const dotGit = path.join(repoRoot, ".git");
  const stat = fs.statSync(dotGit);
  if (stat.isDirectory()) {
    return "main";
  }
  const gitDir = resolveGitDir(repoRoot);
  return path.basename(gitDir);
}

/**
 * For linked worktrees, returns the main repo's git dir (which holds the
 * shared object store). Useful for any plumbing that needs --git-dir of the
 * primary repo.
 */
export function mainGitDir(repoRoot: string): string {
  const dotGit = path.join(repoRoot, ".git");
  const stat = fs.statSync(dotGit);
  if (stat.isDirectory()) {
    return dotGit;
  }
  const wtGitDir = resolveGitDir(repoRoot);
  const commondir = path.join(wtGitDir, "commondir");
  if (fs.existsSync(commondir)) {
    const rel = fs.readFileSync(commondir, "utf8").trim();
    return path.isAbsolute(rel) ? rel : path.resolve(wtGitDir, rel);
  }
  // Heuristic fallback for older worktree layouts.
  return path.resolve(wtGitDir, "..", "..");
}

/** Read the branch named by a local remote HEAD symref without spawning git. */
export function readRemoteHeadBranchDirect(repoRoot: string, remote = "origin"): string | null {
  const refPath = path.join(mainGitDir(repoRoot), "refs", "remotes", remote, "HEAD");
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
