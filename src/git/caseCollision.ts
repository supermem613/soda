import { git } from "./plumbing.js";

export interface CaseVariant {
  path: string;
  blob: string;
}

export interface CaseCollision {
  dir: string;
  lowerKey: string;
  variants: CaseVariant[];
}

function posixDir(p: string): string {
  const i = p.lastIndexOf("/");
  return i < 0 ? "" : p.slice(0, i);
}

/**
 * Group tracked entries that differ only by case into collisions. On a
 * case-insensitive filesystem such entries cannot both exist as physical
 * files, so at most one can ever match the working tree. A group is a collision
 * only when it holds two or more distinct actual paths. A repeated identical
 * path is not a collision.
 */
export function parseCaseCollisions(entries: CaseVariant[]): CaseCollision[] {
  const groups = new Map<string, CaseVariant[]>();
  for (const entry of entries) {
    const key = entry.path.toLowerCase();
    const bucket = groups.get(key);
    if (bucket) {
      bucket.push(entry);
    } else {
      groups.set(key, [entry]);
    }
  }
  const collisions: CaseCollision[] = [];
  for (const [lowerKey, variants] of groups) {
    const distinctPaths = new Set(variants.map((v) => v.path));
    if (distinctPaths.size < 2) {
      continue;
    }
    const sorted = [...variants].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    collisions.push({ dir: posixDir(sorted[0].path), lowerKey, variants: sorted });
  }
  collisions.sort((a, b) => (a.lowerKey < b.lowerKey ? -1 : a.lowerKey > b.lowerKey ? 1 : 0));
  return collisions;
}

/**
 * Read the git index and return case-only path collisions among tracked
 * entries. Reads `git ls-files -s`. Returns an empty array when git cannot be
 * read so callers never act on a partial view. Detection only, no mutation.
 */
export function caseCollidingEntries(repoRoot: string): CaseCollision[] {
  const result = git(["ls-files", "-s"], { cwd: repoRoot });
  if (result.status !== 0) {
    return [];
  }
  const entries: CaseVariant[] = [];
  for (const line of result.stdout.split("\n")) {
    if (!line) {
      continue;
    }
    const tab = line.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    // git ls-files -s columns: <mode> <blob> <stage>\t<path>
    const meta = line.slice(0, tab).split(/\s+/);
    const path = line.slice(tab + 1);
    const blob = meta[1] ?? "";
    entries.push({ path, blob });
  }
  return parseCaseCollisions(entries);
}
