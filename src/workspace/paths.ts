import { fs } from "../platform/hostFs.js";
import path from "node:path";
import crypto from "node:crypto";

import { mainGitDir } from "../git/head.js";
import { notInRepo } from "../errors.js";

/**
 * Walk up from `start` looking for `.git` (file or directory).
 * Pure fs walk; never spawns git. Returns the directory that contains `.git`,
 * or throws SodaError if not in a repo.
 */
export function findRepoRoot(start: string): string {
  let dir = path.resolve(start);
  for (;;) {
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

/**
 * soda's per-repo storage root: `<main-repo-root>/.sd`, a sibling of the common
 * `.git`. Resolved from the common git dir so every linked worktree shares one
 * `.sd` (per-worktree state still separates under `worktrees/<wt>/`). The
 * directory is kept out of git via `.git/info/exclude` (see `ensureSdExcluded`).
 */
export function repoWorkspaceDir(repoRoot: string): string {
  const commonGitDir = mainGitDir(repoRoot);
  return path.join(path.dirname(commonGitDir), ".sd");
}

export function metaPath(workspaceDir: string): string {
  return path.join(workspaceDir, "meta.json");
}

/**
 * True when `<repo>/.sd` carries a complete soda workspace: both the meta
 * descriptor and the durable repo identity exist. This is the initialization
 * gate predicate. A bare `.sd` (for example a stray `.sd/journal` a journal
 * write left behind) is NOT initialized. Pure fs: never spawns git, never
 * creates state.
 */
export function isWorkspaceInitialized(repoRoot: string): boolean {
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

export function counterPath(workspaceDir: string): string {
  return path.join(workspaceDir, "cl-counter");
}

export function streamsPath(workspaceDir: string): string {
  return path.join(workspaceDir, "streams.json");
}

export function gitInterlockHooksDir(workspaceDir: string): string {
  return path.join(workspaceDir, "git-hooks");
}

export function gitInterlockTrustedHooksDir(workspaceDir: string): string {
  return path.join(workspaceDir, "git-hooks-trusted");
}

export function gitInterlockMetaPath(workspaceDir: string): string {
  return path.join(workspaceDir, "git-hooks-meta.json");
}

export function worktreesRoot(workspaceDir: string): string {
  return path.join(workspaceDir, "worktrees");
}

export function shelvesRoot(workspaceDir: string): string {
  return path.join(workspaceDir, "shelves");
}

/**
 * Durable unified review sessions (vdiff/tdiff/sd review) live under
 * `<workspace>/.sd/review/sessions/<id>/`.
 */
export function reviewSessionsRoot(workspaceDir: string): string {
  return path.join(workspaceDir, "review", "sessions");
}

export function reviewSessionDir(workspaceDir: string, sessionId: string): string {
  return path.join(reviewSessionsRoot(workspaceDir), sessionId);
}

export function worktreeDir(workspaceDir: string, wtName: string): string {
  return path.join(worktreesRoot(workspaceDir), wtName);
}

export function pendingPath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "pending.json");
}

export function statePath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "state.json");
}

export function conflictsPath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "conflicts.json");
}

export function mergeTransactionPath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "merge-transaction.json");
}

export function unsubmitTransactionPath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "unsubmit-transaction.json");
}

/**
 * The resolution cache lives at the WORKSPACE root, not under a worktree: a
 * resolution is content-addressed by tripleHash and reusable across every stream
 * and worktree of the repo. It shares the WORKSPACE lock domain with
 * conflicts.json, so its read-modify-write is serialized by the lock the
 * recorder and resolver already hold.
 */
export function resolutionCachePath(workspaceDir: string): string {
  return path.join(workspaceDir, "resolution-cache.json");
}

export function carryJournalPath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "carry-journal.json");
}

/**
 * Directory whose `.lock` serializes a worktree's carry-journal gate against a
 * concurrent pull. Distinct from the WORKSPACE and WORKTREE lock dirs so a mutator
 * can hold it as the OUTERMOST lock while its body re-enters those inner locks,
 * without tripping proper-lockfile's non-reentrancy.
 */
export function carryGuardDir(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "carry-guard");
}

export function unsubmitGuardDir(workspaceDir: string): string {
  return path.join(workspaceDir, "unsubmit-guard");
}

export function submitAtomicDir(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "submit-atomic");
}

export function scratchIndexPath(workspaceDir: string, wtName: string): string {
  return path.join(worktreeDir(workspaceDir, wtName), "scratch.idx");
}

/**
 * The CL-counter prefix for `<prefix>.<seq>` changelist ids. Derived from the
 * repo's first commit so it is stable across path moves; falls back to a hash
 * of the repo root for an unborn repo. Four hex chars keeps concurrent clones'
 * counters visually distinct.
 */
export function clonePrefixFor(firstCommitSha: string | null, repoRoot: string): string {
  if (firstCommitSha && firstCommitSha.length >= 4) {
    return firstCommitSha.substring(0, 4);
  }
  return crypto.createHash("sha1").update(repoRoot, "utf8").digest("hex").substring(0, 4);
}

export function ensureDir(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
}

/**
 * Lazily ensure `<repo>/.sd/worktrees/<wt>/` and the shelves dir exist.
 */
export function ensureRepoLayout(workspaceDir: string, wtName: string): void {
  ensureDir(worktreeDir(workspaceDir, wtName));
  ensureDir(shelvesRoot(workspaceDir));
}

/**
 * Ensure `/.sd/` is listed in the repo's `.git/info/exclude` so the in-repo
 * workspace never shows up as an untracked path. Per-clone and uncommitted: it
 * does not touch the shared `.gitignore`, so soda imposes nothing on
 * collaborators. Idempotent.
 */
export function ensureSdExcluded(repoRoot: string): void {
  const infoDir = path.join(mainGitDir(repoRoot), "info");
  const excludePath = path.join(infoDir, "exclude");
  const line = "/.sd/";
  let body = "";
  try {
    body = fs.readFileSync(excludePath, "utf8");
  } catch {
    // exclude file may not exist yet; we'll create it.
  }
  const has = body.split(/\r?\n/).some((l) => l.trim() === line);
  if (has) {
    return;
  }
  ensureDir(infoDir);
  const sep = body.length === 0 || body.endsWith("\n") ? "" : "\n";
  fs.appendFileSync(excludePath, `${sep}${line}\n`, "utf8");
}
