import { formatIndexLsFilesS } from "../git/indexRead.js";
import type { ProcResult } from "../platform/proc.js";

/**
 * Grits has no ls-files PAL slot. While grits is on, soda reads the worktree
 * index (including linked gitdirs) and emits `git ls-files -s` text so that
 * path does not spawn git.
 */
export function gitLsFilesSFromIndex(repoRoot: string): ProcResult | null {
  const text = formatIndexLsFilesS(repoRoot);
  if (text === null) {
    return null;
  }
  return { status: 0, stdout: Buffer.from(text, "utf8"), stderr: "" };
}
