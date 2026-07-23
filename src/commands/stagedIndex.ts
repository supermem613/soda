import path from "node:path";

import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";

function normalizePath(value: string): string {
  return path.posix.normalize(value.replace(/\\/g, "/"));
}

// Read the worktree status once and collect every path whose index (staged)
// side differs from HEAD. Submit checks many files against this set, so the
// full-worktree status must run a single time. Running it per file made submit
// O(N) full-status scans. The skip codes match assertNoStagedIndexChange: a
// leading ' ', '?', or '!' means no staged change, an untracked path, or an
// ignored path, none of which is a staged index change we must refuse.
export function stagedIndexPaths(repoRoot: string): Set<string> {
  const status = pal.index.statusFull(repoRoot);
  const entries = status.stdout.split("\0");
  const staged = new Set<string>();

  for (const entry of entries) {
    if (!entry) {
      continue;
    }

    const statusCode = entry.slice(0, 2);
    if (statusCode[0] === " " || statusCode[0] === "?" || statusCode[0] === "!") {
      continue;
    }

    staged.add(normalizePath(entry.slice(3)));
  }

  return staged;
}

export function assertPathNotStaged(depot: string, rel: string, stagedPaths: Set<string>): void {
  if (stagedPaths.has(normalizePath(rel))) {
    throw new SodaError({
      sdMessage: `${depot} - has staged changes in the git index.`,
      hint: `git reset HEAD ${rel} first.`,
    });
  }
}

export function assertNoStagedIndexChange(depot: string, rel: string, repoRoot: string): void {
  assertPathNotStaged(depot, rel, stagedIndexPaths(repoRoot));
}
