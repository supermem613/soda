import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import crypto from "node:crypto";

import { notInRepo } from "../errors.js";

/**
 * Soda's authoritative storage root. Always ~/.sd/. The test runner sandboxes
 * HOME/USERPROFILE before tests so os.homedir() naturally points at a tmpdir
 * during tests — no env var read in production code.
 */
export function sodaHome(): string {
  return path.join(os.homedir(), ".sd");
}

export function reposRoot(): string {
  return path.join(sodaHome(), "repos");
}

export function registryPath(): string {
  return path.join(sodaHome(), "index.json");
}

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
 * Repo id = SHA1 of canonical (realpath, lowercased on Windows) repo root.
 * Stable for the life of the repo at that path. Path moves are recovered via
 * the registry by firstCommitSha (handled in repoMeta module).
 */
export function repoIdFor(repoRoot: string): string {
  const real = fs.realpathSync.native(repoRoot);
  const canonical = process.platform === "win32" ? real.toLowerCase() : real;
  return crypto.createHash("sha1").update(canonical, "utf8").digest("hex");
}

export function clonePrefix(repoId: string): string {
  return repoId.substring(0, 4);
}

export function repoDir(repoId: string): string {
  return path.join(reposRoot(), repoId);
}

export function metaPath(repoId: string): string {
  return path.join(repoDir(repoId), "meta.json");
}

export function counterPath(repoId: string): string {
  return path.join(repoDir(repoId), "cl-counter");
}

export function revmapPath(repoId: string): string {
  return path.join(repoDir(repoId), "revmap.json");
}

export function worktreesRoot(repoId: string): string {
  return path.join(repoDir(repoId), "worktrees");
}

export function shelvesRoot(repoId: string): string {
  return path.join(repoDir(repoId), "shelves");
}

export function worktreeDir(repoId: string, wtName: string): string {
  return path.join(worktreesRoot(repoId), wtName);
}

export function pendingPath(repoId: string, wtName: string): string {
  return path.join(worktreeDir(repoId, wtName), "pending.json");
}

export function statePath(repoId: string, wtName: string): string {
  return path.join(worktreeDir(repoId, wtName), "state.json");
}

export function scratchIndexPath(repoId: string, wtName: string): string {
  return path.join(worktreeDir(repoId, wtName), "scratch.idx");
}

export function ensureDir(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
}

/**
 * Lazily ensure ~/.sd/repos/<repoId>/worktrees/<wt>/ exists.
 */
export function ensureRepoLayout(repoId: string, wtName: string): void {
  ensureDir(worktreeDir(repoId, wtName));
  ensureDir(shelvesRoot(repoId));
}

/**
 * List every repo id currently tracked under ~/.sd/repos/. Used by sd changes
 * -s pending which spans repos so a user can see in-flight work from anywhere.
 * Returns an empty list when the sodaHome doesn't exist yet.
 */
export function listRepoIds(): string[] {
  const root = reposRoot();
  if (!fs.existsSync(root)) {
    return [];
  }
  try {
    return fs.readdirSync(root, { withFileTypes: true })
      .filter((d) => d.isDirectory())
      .map((d) => d.name);
  } catch {
    return [];
  }
}

export function listWorktreesForRepo(repoId: string): string[] {
  const root = worktreesRoot(repoId);
  if (!fs.existsSync(root)) {
    return [];
  }
  try {
    return fs.readdirSync(root, { withFileTypes: true })
      .filter((d) => d.isDirectory())
      .map((d) => d.name);
  } catch {
    return [];
  }
}
