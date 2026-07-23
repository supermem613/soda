import path from "node:path";

import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";

function normalizePath(value: string): string {
  return path.posix.normalize(value.replace(/\\/g, "/"));
}

// List every path whose index (staged) side differs from HEAD. Submit checks
// many opened files against this set, so the probe must run a single time.
// Running it per file made submit O(N) probes. This is a pure index-vs-HEAD
// diff: it never stats the worktree and never enumerates untracked files, so it
// costs the same whether the changelist has one file or thousands. The earlier
// full-worktree `status --untracked-files=all` produced the same staged set but
// paid for a whole-worktree scan the guard never needed. `diff --cached
// --name-only -z` emits only staged paths, so there is no status prefix to strip
// and no untracked or ignored entry to skip.
export function stagedIndexPaths(repoRoot: string): Set<string> {
  const diff = pal.index.stagedNames(repoRoot);
  const entries = diff.stdout.split("\0");
  const staged = new Set<string>();

  for (const entry of entries) {
    if (!entry) {
      continue;
    }

    staged.add(normalizePath(entry));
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
