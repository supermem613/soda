import fs from "node:fs";
import path from "node:path";
import { git } from "../git/plumbing.js";
import { mainGitDir } from "../git/head.js";
import { ConfigResolver } from "../config/resolver.js";
import { readSidequests, mutateSidequests } from "./sidequests.js";

/**
 * Default sidequest location when neither --root nor `sidequest.root` is set: a
 * per-repo dir OUTSIDE the working tree, keyed off the MAIN repo root so every
 * linked worktree resolves the same place.
 */
function defaultSidequestRoot(repoRoot: string): string {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  return path.join(path.dirname(mainRepoRoot), ".sd-sidequests", path.basename(mainRepoRoot));
}

/** Resolve the directory under which a repo's sidequest worktrees live. */
export function resolveSidequestRoot(repoRoot: string, workspaceDir: string, rootOpt?: string): string {
  if (rootOpt) {
    return path.resolve(rootOpt);
  }
  const configured = new ConfigResolver({ repoRoot, workspaceDir }).resolve("sidequest.root");
  return configured ? path.resolve(configured.value) : defaultSidequestRoot(repoRoot);
}

/**
 * Best-effort physical removal of a sidequest worktree directory. Reconciles
 * git's admin record, then removes the directory. A directory pinned by another
 * process (e.g. a CLI whose cwd is inside it) cannot be removed now; that is not
 * an error here. Returns whether the directory is gone afterward.
 */
export function tryRemoveWorktreeDir(repoRoot: string, dir: string): boolean {
  // --force removes git's admin record and the tracked files; on a cwd-pinned
  // dir it leaves an empty husk and returns non-zero, which is fine here.
  git(["worktree", "remove", "--force", dir], { cwd: repoRoot });
  git(["worktree", "prune"], { cwd: repoRoot });
  if (!fs.existsSync(dir)) {
    return true;
  }
  try {
    fs.rmSync(dir, { recursive: true, force: true });
  } catch {
    // Best-effort: a still-pinned husk is reclaimed on a later attempt.
  }
  return !fs.existsSync(dir);
}

/**
 * Reclaim this workspace's `orphaned` sidequest entries best-effort. Used at
 * `sidequest start` so a husk left by an earlier finish/abandon is cleaned
 * before new work begins. Registry-scoped only: it never scans the filesystem,
 * and a still-pinned husk must NEVER fail the caller.
 */
export async function sweepOrphanedSidequests(repoRoot: string, workspaceDir: string): Promise<void> {
  let names: Array<{ name: string; path: string }>;
  try {
    const registry = readSidequests(workspaceDir);
    names = Object.values(registry.sidequests)
      .filter((e) => e.state === "orphaned")
      .map((e) => ({ name: e.name, path: e.path }));
  } catch {
    return;
  }
  for (const e of names) {
    try {
      if (tryRemoveWorktreeDir(repoRoot, e.path)) {
        await mutateSidequests(workspaceDir, (s) => {
          delete s.sidequests[e.name];
        });
      }
    } catch {
      // A still-pinned husk must never fail sidequest start.
    }
  }
}

export interface SidequestAudit {
  /** Directories that are reclaimable (orphaned husks + stray dirs not backed by a live sidequest). */
  reclaimable: string[];
  /** With fix: directories actually removed. */
  removed: string[];
  /** With fix: directories that could not be removed (still pinned). */
  retained: string[];
}

/**
 * Audit the full sidequest root for reclaimable directories: registry `orphaned`
 * husks plus any stray directory under the root not backed by a live (`active`
 * or `finishing`) sidequest. With `fix`, remove each best-effort and drop a
 * matching registry entry. Used by `sd doctor [--fix]`; it never throws.
 */
export async function auditSidequestRoot(
  repoRoot: string,
  workspaceDir: string,
  root: string,
  opts: { fix: boolean },
): Promise<SidequestAudit> {
  let entries: Array<{ name: string; path: string; state: string }> = [];
  try {
    entries = Object.values(readSidequests(workspaceDir).sidequests);
  } catch {
    entries = [];
  }
  const liveDirs = new Set(
    entries.filter((e) => e.state === "active" || e.state === "finishing").map((e) => path.resolve(e.path)),
  );

  // resolved path -> display path, deduped across the registry and the filesystem.
  const candidates = new Map<string, string>();
  for (const e of entries) {
    if (e.state === "orphaned") {
      candidates.set(path.resolve(e.path), e.path);
    }
  }
  let dirents: fs.Dirent[] = [];
  try {
    dirents = fs.readdirSync(root, { withFileTypes: true });
  } catch {
    // Root absent: only registry orphans (if any) are reclaimable.
  }
  for (const d of dirents) {
    if (!d.isDirectory()) {
      continue;
    }
    const full = path.join(root, d.name);
    const resolved = path.resolve(full);
    if (liveDirs.has(resolved)) {
      continue;
    }
    candidates.set(resolved, full);
  }

  const reclaimable = [...candidates.values()];
  if (!opts.fix) {
    return { reclaimable, removed: [], retained: [] };
  }

  const removed: string[] = [];
  const retained: string[] = [];
  for (const [resolved, display] of candidates) {
    if (tryRemoveWorktreeDir(repoRoot, display)) {
      removed.push(display);
      const match = entries.find((e) => path.resolve(e.path) === resolved);
      if (match) {
        await mutateSidequests(workspaceDir, (s) => {
          delete s.sidequests[match.name];
        });
      }
    } else {
      retained.push(display);
    }
  }
  return { reclaimable, removed, retained };
}
