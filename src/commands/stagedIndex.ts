import path from "node:path";

import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";

function normalizePath(value: string): string {
  return path.posix.normalize(value.replace(/\\/g, "/"));
}

export function assertNoStagedIndexChange(depot: string, rel: string, repoRoot: string): void {
  const relPath = normalizePath(rel);
  const status = pal.index.statusFull(repoRoot);
  const entries = status.stdout.split("\0");

  for (const entry of entries) {
    if (!entry) {
      continue;
    }

    const statusCode = entry.slice(0, 2);
    if (statusCode[0] === " " || statusCode[0] === "?" || statusCode[0] === "!") {
      continue;
    }

    const entryPath = normalizePath(entry.slice(3));
    if (entryPath === relPath) {
      throw new SodaError({
        sdMessage: `${depot} - has staged changes in the git index.`,
        hint: `git reset HEAD ${rel} first.`,
      });
    }
  }
}
