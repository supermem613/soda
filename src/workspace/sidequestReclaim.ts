import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { pal } from "../git/pal.js";
import { mainGitDir } from "../git/head.js";
import { ConfigResolver } from "../config/resolver.js";
import { profileSidequestsRoot } from "../config/paths.js";
import { readGlobalSidequests, mutateGlobalSidequests } from "./globalSidequests.js";
import type { SidequestEntry } from "../domain/types.js";

/**
 * Resolve the directory under which a repo's sidequest worktrees live: an
 * explicit --root, else the configured `sidequest.root`, else the global
 * well-known root `~/.sd/sidequests`. The global default keeps every sidequest in
 * one place, addressable from any repo, with a name unique by construction.
 */
export function resolveSidequestRoot(repoRoot: string, workspaceDir: string, rootOpt?: string, homeDir?: string): string {
  if (rootOpt) {
    return path.resolve(rootOpt);
  }
  const configured = new ConfigResolver({ repoRoot, workspaceDir }).resolve("sidequest.root");
  return configured ? path.resolve(configured.value) : profileSidequestsRoot(homeDir);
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
  pal.worktree.removeForce(dir, repoRoot);
  pal.worktree.prune(repoRoot);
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
 * Reclaim THIS repo's `orphaned` sidequest entries best-effort. Used at
 * `sidequest start` so a husk left by an earlier finish/abandon is cleaned before
 * new work begins. The global registry is shared across repos, so this is scoped
 * to entries whose `repoRoot` backlink is this repo: each husk is removed with the
 * git admin record of the repo that actually owns it. Registry-scoped only: it
 * never scans the filesystem, and a still-pinned husk must NEVER fail the caller.
 */
export async function sweepOrphanedSidequests(repoRoot: string, homeDir?: string): Promise<void> {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  let targets: Array<{ name: string; path: string }>;
  try {
    targets = Object.values(readGlobalSidequests(homeDir).sidequests)
      .filter((e) => e.state === "orphaned" && path.resolve(e.repoRoot) === path.resolve(mainRepoRoot))
      .map((e) => ({ name: e.name, path: e.path }));
  } catch {
    return;
  }
  for (const e of targets) {
    try {
      if (tryRemoveWorktreeDir(repoRoot, e.path)) {
        await mutateGlobalSidequests(homeDir, (s) => {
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
 * Audit the sidequest root for reclaimable directories: registry `orphaned` husks
 * plus any stray directory under the root not backed by a live (`active` or
 * `finishing`) sidequest. With `fix`, remove each best-effort and drop a matching
 * registry entry. Used by `sd doctor [--fix]`; it never throws.
 *
 * The root (`~/.sd/sidequests`) is SHARED across every repo, so `liveDirs` is
 * computed from the WHOLE global registry: a directory backed by another repo's
 * live sidequest is never mistaken for stray and reclaimed here. Each removal
 * targets the owning repo's git admin record when a registry entry backs the dir.
 */
export async function auditSidequestRoot(
  repoRoot: string,
  root: string,
  opts: { fix: boolean; homeDir?: string },
): Promise<SidequestAudit> {
  let entries: SidequestEntry[] = [];
  try {
    entries = Object.values(readGlobalSidequests(opts.homeDir).sidequests);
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
  let dirents: import("node:fs").Dirent[] = [];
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
    const match = entries.find((e) => path.resolve(e.path) === resolved);
    // Remove with the owning repo's admin record when a registry entry backs the
    // dir; for a truly stray dir, fall back to the auditing repo.
    const ownerRepoRoot = match ? match.repoRoot : repoRoot;
    if (tryRemoveWorktreeDir(ownerRepoRoot, display)) {
      removed.push(display);
      if (match) {
        await mutateGlobalSidequests(opts.homeDir, (s) => {
          delete s.sidequests[match.name];
        });
      }
    } else {
      retained.push(display);
    }
  }
  return { reclaimable, removed, retained };
}
