import path from "node:path";
import { mainGitDir } from "../git/head.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";

type SidequestRegistryEntry = {
  wtName?: string;
  repoRoot?: string;
  path?: string;
  state?: string;
  stream?: string;
  originStream?: string;
  owner?: string;
  baseSha?: string;
  name?: string;
  mergedCommit?: string;
  mergeCommit?: string;
};

export type { SidequestRegistryEntry };

function findSidequestRegistryEntry(repoRoot: string, wtName: string, homeDir?: string, expectedState?: string): SidequestRegistryEntry | undefined {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  const registry = readGlobalSidequests(homeDir) as { sidequests?: Record<string, SidequestRegistryEntry> };
  return Object.values(registry.sidequests ?? {}).find(
    (entry) =>
      entry.wtName === wtName &&
      entry.repoRoot === mainRepoRoot &&
      (expectedState === undefined || entry.state === expectedState),
  );
}

export function activeSidequestFor(repoRoot: string, wtName: string, homeDir?: string): SidequestRegistryEntry | undefined {
  return findSidequestRegistryEntry(repoRoot, wtName, homeDir, "active");
}

export function sidequestEntryForWorktree(repoRoot: string, wtName: string, homeDir?: string): SidequestRegistryEntry | undefined {
  return findSidequestRegistryEntry(repoRoot, wtName, homeDir);
}

/**
 * True when this worktree is a terminal `orphaned` sidequest husk. A from-inside
 * finish hollows the checkout but keeps the dir + its `.git`, so the worktree is
 * a live git worktree with a full HEAD and an empty tree. Callers use this to
 * treat the husk as terminal: its emptied tree must never be surfaced or recorded
 * as pending deletions. Best-effort: any lookup failure reports false so normal
 * discovery proceeds.
 */
export function isOrphanedSidequestWorktree(repoRoot: string, wtName: string, homeDir?: string): boolean {
  try {
    return findSidequestRegistryEntry(repoRoot, wtName, homeDir, "orphaned") !== undefined;
  } catch {
    return false;
  }
}
