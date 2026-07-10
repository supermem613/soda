import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { pal } from "../git/pal.js";
import { mainGitDir } from "../git/head.js";
import { ConfigResolver } from "../config/resolver.js";
import { profileSidequestsRoot } from "../config/paths.js";
import { readGlobalSidequests, mutateGlobalSidequests } from "./globalSidequests.js";
import type { SidequestEntry } from "../domain/types.js";
import { resolveRepoWorktreePath } from "../commands/pathPolicy.js";

/**
 * Resolve the directory under which a repo's sidequest worktrees live: an
 * explicit --root, else the configured `sidequest.root`, else the global
 * well-known root `~/.sd/sidequests`. The global default keeps every sidequest in
 * one place, addressable from any repo, with a name unique by construction.
 */
export function resolveSidequestRoot(repoRoot: string, workspaceDir: string, rootOpt?: string, homeDir?: string, workingDir = process.cwd()): string {
  if (rootOpt) {
    return resolveRepoWorktreePath(workingDir, rootOpt);
  }
  const configured = new ConfigResolver({ repoRoot, workspaceDir }).resolve("sidequest.root");
  return configured ? path.resolve(configured.value) : profileSidequestsRoot(homeDir);
}

/**
 * The main repo that owns a worktree directory, resolved from its `.git`
 * backlink, or null when the dir is not a git worktree with a readable pointer.
 * Reclamation is scoped by this so `sd doctor` in one repo never removes another
 * repo's sidequest worktree that happens to share the well-known root. Pure fs
 * walk mirroring `mainGitDir`; never spawns git.
 */
export function worktreeDirOwner(dir: string): string | null {
  try {
    const dotGit = path.join(dir, ".git");
    const stat = fs.statSync(dotGit);
    if (stat.isDirectory()) {
      // A primary repo checked out here, not a linked worktree: it owns itself.
      return path.resolve(dir);
    }
    const content = fs.readFileSync(dotGit, "utf8").trim();
    const line = content.split(/\r?\n/).find((l) => l.startsWith("gitdir: "));
    if (!line) {
      return null;
    }
    const gd = line.substring("gitdir: ".length).trim();
    const wtGitDir = path.isAbsolute(gd) ? gd : path.resolve(dir, gd);
    const commondir = path.join(wtGitDir, "commondir");
    let commonGitDir: string;
    if (fs.existsSync(commondir)) {
      const rel = fs.readFileSync(commondir, "utf8").trim();
      commonGitDir = path.isAbsolute(rel) ? rel : path.resolve(wtGitDir, rel);
    } else {
      commonGitDir = path.resolve(wtGitDir, "..", "..");
    }
    return path.resolve(path.dirname(commonGitDir));
  } catch {
    return null;
  }
}

/**
 * Clear the read-only attribute from a path and its whole subtree. On Windows
 * `fs.rmSync({ force: true })` still throws EPERM on read-only files, so this
 * runs before a retry. Best-effort per node; a hard blocker (a live cwd pin)
 * surfaces from the retry, not here.
 */
function clearReadOnlyRecursive(target: string): void {
  let stat: import("node:fs").Stats;
  try {
    stat = fs.lstatSync(target);
  } catch {
    return;
  }
  try {
    fs.chmodSync(target, 0o700);
  } catch {
    // Attribute clear is best-effort; removal will report any real blocker.
  }
  if (stat.isDirectory()) {
    let children: string[] = [];
    try {
      children = fs.readdirSync(target);
    } catch {
      return;
    }
    for (const child of children) {
      clearReadOnlyRecursive(path.join(target, child));
    }
  }
}

function removePathFallback(target: string): boolean {
  if (!fs.existsSync(target)) {
    return true;
  }
  try {
    fs.rmSync(target, { recursive: true, force: true });
  } catch {
    clearReadOnlyRecursive(target);
    try {
      fs.rmSync(target, { recursive: true, force: true });
    } catch {
      return false;
    }
  }
  return !fs.existsSync(target);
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
    // A read-only file (common for Windows checkouts) blocks rm even with
    // force. Clear the attribute across the tree and retry once. A dir still
    // pinned as a live process cwd cannot be removed now and is reclaimed on a
    // later attempt.
    clearReadOnlyRecursive(dir);
    try {
      fs.rmSync(dir, { recursive: true, force: true });
    } catch {
      // Best-effort: a still-pinned husk is reclaimed on a later attempt.
    }
  }
  return !fs.existsSync(dir);
}

/**
 * Best-effort reclaim of a worktree's disk footprint WITHOUT removing the
 * directory itself: delete every entry under `dir` except the `.git` link.
 *
 * A from-inside sidequest finish stands in the worktree as its process cwd, so
 * it cannot remove the directory it runs in, and a follow-up `sd status` there
 * still resolves the repo through `.git`. Emptying the heavy checkout (working
 * files, build outputs, installed deps) reclaims the disk now while leaving a
 * valid, if empty, git worktree that a later `sidequest start` or
 * `sd doctor --fix` sweep removes cleanly. Never throws: a locked entry simply
 * survives to the next reclaim.
 */
export function hollowWorktreeDir(dir: string): void {
  let children: string[];
  try {
    children = fs.readdirSync(dir);
  } catch {
    return;
  }
  for (const child of children) {
    // Keep the `.git` link so the dir stays a resolvable git worktree: the
    // running command's cwd and a follow-up status still find the repo, and the
    // later sweep can remove it through git's admin record.
    if (child === ".git") {
      continue;
    }
    const target = path.join(dir, child);
    try {
      fs.rmSync(target, { recursive: true, force: true });
    } catch {
      clearReadOnlyRecursive(target);
      try {
        fs.rmSync(target, { recursive: true, force: true });
      } catch {
        // Best-effort: a still-locked entry is reclaimed on a later sweep.
      }
    }
  }
}

export type PhysicalRemover = (repoRoot: string, dir: string) => boolean;

export interface ReclaimedSidequest {
  name: string;
  path: string;
  status: "removed" | "retained" | "skipped";
}

export interface ReclaimEngineOptions {
  currentCwd?: string;
}

function cwdContainsPath(cwd: string, target: string): boolean {
  const resolvedCwd = path.resolve(cwd);
  const resolvedTarget = path.resolve(target);
  const relative = path.relative(resolvedTarget, resolvedCwd);
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
}

export async function reclaimRegisteredOrphanedSidequests(
  targets: Array<{ name: string; path: string; repoRoot: string }>,
  homeDir?: string,
  remover: PhysicalRemover = tryRemoveWorktreeDir,
  opts: ReclaimEngineOptions = {},
): Promise<ReclaimedSidequest[]> {
  const results: ReclaimedSidequest[] = [];
  const registry = readGlobalSidequests(homeDir);
  for (const target of targets) {
    const entry = registry.sidequests[target.name];
    if (entry && entry.state !== "orphaned") {
      results.push({ name: target.name, path: target.path, status: "skipped" });
      continue;
    }
    if (opts.currentCwd && cwdContainsPath(opts.currentCwd, target.path)) {
      results.push({ name: target.name, path: target.path, status: "retained" });
      continue;
    }
    try {
      const originRepoMissing = !fs.existsSync(target.repoRoot);
      const removed = originRepoMissing ? removePathFallback(target.path) : remover(target.repoRoot, target.path);
      if (removed) {
        await mutateGlobalSidequests(homeDir, (s) => {
          delete s.sidequests[target.name];
        });
        results.push({ name: target.name, path: target.path, status: "removed" });
      } else {
        results.push({ name: target.name, path: target.path, status: "retained" });
      }
    } catch {
      results.push({ name: target.name, path: target.path, status: "retained" });
    }
  }
  return results;
}

/**
 * Reclaim THIS repo's `orphaned` sidequest entries best-effort. Used at
 * `sidequest start` so a husk left by an earlier finish/abandon is cleaned before
 * new work begins. The global registry is shared across repos, so this is scoped
 * to entries whose `repoRoot` backlink is this repo: each husk is removed with the
 * git admin record of the repo that actually owns it. Registry-scoped only: it
 * never scans the filesystem, and a still-pinned husk must NEVER fail the caller.
 */
export async function sweepOrphanedSidequests(repoRoot: string, homeDir?: string, remover: PhysicalRemover = tryRemoveWorktreeDir): Promise<void> {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  let targets: Array<{ name: string; path: string; repoRoot: string }>;
  try {
    targets = Object.values(readGlobalSidequests(homeDir).sidequests)
      .filter((e) => e.state === "orphaned" && path.resolve(e.repoRoot) === path.resolve(mainRepoRoot))
      .map((e) => ({ name: e.name, path: e.path, repoRoot: e.repoRoot }));
  } catch {
    return;
  }
  try {
    await reclaimRegisteredOrphanedSidequests(targets, homeDir, remover, { currentCwd: process.cwd() });
  } catch {
    // Auto-sweep is best-effort and must never fail a caller due to a registry
    // read or reclaim error; the orphan remains registered for a later sweep.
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
 * Audit the sidequest root for reclaimable directories, scoped to THIS repo:
 * registry `orphaned` husks whose `repoRoot` backlink is this repo, plus any
 * directory under the root not tracked as a live sidequest that either git
 * attributes to this repo or cannot be attributed to any repo (a truly stray
 * husk a crashed or pinned finish left behind). With `fix`, remove each
 * best-effort and drop a matching registry entry. Used by `sd doctor [--fix]`;
 * it never throws.
 *
 * The root (`~/.sd/sidequests`) is SHARED across every repo. A directory backed
 * by ANOTHER repo's registry entry or git worktree is NEVER reported or reclaimed
 * here, so `sd doctor` in one repo never touches another repo's sidequests. Only
 * ownerless junk and this repo's own husks are in scope.
 */
export async function auditSidequestRoot(
  repoRoot: string,
  root: string,
  opts: { fix: boolean; homeDir?: string },
): Promise<SidequestAudit> {
  const mainRepoRoot = path.resolve(path.dirname(mainGitDir(repoRoot)));
  let entries: SidequestEntry[] = [];
  try {
    entries = Object.values(readGlobalSidequests(opts.homeDir).sidequests);
  } catch {
    entries = [];
  }

  // Every registry entry indexed by resolved worktree path, so a dir backed by
  // ANY repo's entry is attributed to that repo and never blamed on this one.
  const entryByPath = new Map<string, SidequestEntry>();
  for (const e of entries) {
    entryByPath.set(path.resolve(e.path), e);
  }
  const ownsEntry = (e: SidequestEntry): boolean => path.resolve(e.repoRoot) === mainRepoRoot;

  // resolved path -> display path, deduped across the registry and the filesystem.
  const candidates = new Map<string, string>();

  // 1) This repo's orphaned husks, even when the dir is already gone (a dangling
  //    registry entry is reclaimable bookkeeping).
  for (const e of entries) {
    if (ownsEntry(e) && e.state === "orphaned") {
      candidates.set(path.resolve(e.path), e.path);
    }
  }

  // 2) Dirs under the shared root, scoped to this repo by ownership.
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
    const backing = entryByPath.get(resolved);
    if (backing) {
      // Registry-backed: reclaim only this repo's own orphaned husk. Another
      // repo's dir, live or orphaned, is left untouched.
      if (ownsEntry(backing) && backing.state === "orphaned") {
        candidates.set(resolved, full);
      }
      continue;
    }
    // Untracked dir: reclaim when git attributes it to this repo, or when it
    // cannot be attributed to any repo (ownerless junk safe to clean).
    const owner = worktreeDirOwner(full);
    if (owner === null || owner === mainRepoRoot) {
      candidates.set(resolved, full);
    }
  }

  const reclaimable = [...candidates.values()];
  if (!opts.fix) {
    return { reclaimable, removed: [], retained: [] };
  }

  const removed: string[] = [];
  const retained: string[] = [];
  for (const [resolved, display] of candidates) {
    // Candidates are either this repo's own entries or ownerless strays, so
    // remove with this repo's admin record and drop the entry when one exists.
    const match = entryByPath.get(resolved);
    if (tryRemoveWorktreeDir(repoRoot, display)) {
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
