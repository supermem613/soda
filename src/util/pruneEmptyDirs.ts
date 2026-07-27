import path from "node:path";
import { fs } from "../platform/hostFs.js";

/**
 * True when a repo-relative path is soda- or git-owned and must never be
 * removed by clean. The first path segment is the sole determinant: a file that
 * merely contains `.sd` or `.git` deeper in its path is an ordinary file.
 */
export function isProtectedCleanPath(rel: string): boolean {
  const normalized = rel.split("\\").join("/").replace(/\/+$/, "");
  if (normalized.length === 0) {
    return false;
  }
  const first = normalized.split("/")[0];
  return first === ".sd" || first === ".git";
}

export function pruneEmptyDirs(repoRoot: string, removed: string[]): void {
  const dirs = new Set<string>();
  for (const rel of removed) {
    let dir = path.posix.dirname(rel.split("\\").join("/"));
    while (dir && dir !== "." && dir !== "/") {
      dirs.add(dir);
      dir = path.posix.dirname(dir);
    }
  }
  // Deepest first so a parent can become empty once its children are gone.
  for (const dir of [...dirs].sort((a, b) => b.length - a.length)) {
    if (isProtectedCleanPath(dir)) {
      continue;
    }
    const abs = path.join(repoRoot, dir);
    try {
      if (fs.existsSync(abs) && fs.readdirSync(abs).length === 0) {
        fs.rmdirSync(abs);
      }
    } catch {
      // Best-effort tidy-up. A non-empty or vanished dir is not a clean failure.
    }
  }
}
