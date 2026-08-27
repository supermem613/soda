import path from "node:path";
import { mainGitDir } from "../git/head.js";
import { mutateGlobalSidequests, readGlobalSidequests } from "../workspace/globalSidequests.js";
import { isRuntimeString } from "../domain/runtime-type.js";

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
  type AssertionContract = { sidequests?: Record<string, SidequestRegistryEntry> };
const registry = /* SAFETY: asserted as AssertionContract. */ readGlobalSidequests(homeDir) as AssertionContract;
  return Object.values(registry.sidequests ?? {}).find(
    (entry) =>
      entry.wtName === wtName &&
      entry.repoRoot === mainRepoRoot &&
      (expectedState === undefined || entry.state === expectedState),
  );
}

export function activeSidequestFor(repoRoot: string, wtName: string, homeDir?: string): SidequestRegistryEntry | undefined {
  return findSidequestRegistryEntry(repoRoot, wtName, homeDir, "active")
    ?? findSidequestRegistryEntry(repoRoot, wtName, homeDir, "published");
}

export async function publishActiveSidequestFor(repoRoot: string, wtName: string, homeDir?: string): Promise<boolean> {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  let transitioned = false;
  await mutateGlobalSidequests(homeDir, (registry) => {
    const entry = Object.values(registry.sidequests ?? {}).find(
      (candidate) =>
        candidate.wtName === wtName &&
        candidate.repoRoot === mainRepoRoot &&
        candidate.state === "active",
    );
    if (entry) {
      entry.state = "published";
      transitioned = true;
    }
  });
  return transitioned;
}

type RemoteCommandBlockedInSidequestResultContract = { sdMessage: string; hint: string };
export function remoteCommandBlockedInSidequest(entry: SidequestRegistryEntry, command: string): RemoteCommandBlockedInSidequestResultContract {
  if (entry.state === "published") {
    const name = entry.name ?? "<name>";
    return {
      sdMessage: `soda: sd ${command} is not available inside PR-backed sidequest ${name}.`,
      hint: `Use 'sd sync' for the bound source, 'sd status' to inspect metadata, 'sd pull <target>' for the recorded integration target, or 'sd sidequest status ${name}' / 'sd sidequest close ${name}' for lifecycle management.`,
    };
  }

  return {
    sdMessage: `soda: sd ${command} is not allowed from inside an unbound local sidequest.`,
    hint: "Use 'sd push <branch>' to publish and bind the sidequest, or 'sd sidequest refresh' for the local finish workflow.",
  };
}

export function sidequestEntryForWorktree(repoRoot: string, wtName: string, homeDir?: string): SidequestRegistryEntry | undefined {
  return findSidequestRegistryEntry(repoRoot, wtName, homeDir);
}

/**
 * Find the terminal `orphaned` sidequest whose worktree directory is `dirPath`,
 * keyed on the recorded `path` rather than a resolved git root. An empty husk (a
 * from-inside finish that removed the checkout AND its `.git` link, awaiting the
 * reclaim sweep) no longer resolves as a git worktree, so the wtName+repoRoot
 * lookup cannot reach it and the recorded `path` is the only stable handle left.
 * Returns undefined when no orphaned husk is registered at that path.
 */
export function orphanedSidequestEntryByPath(dirPath: string, homeDir?: string): SidequestRegistryEntry | undefined {
  const resolved = path.resolve(dirPath);
  type AssertionContract2 = { sidequests?: Record<string, SidequestRegistryEntry> };
const registry = /* SAFETY: asserted as AssertionContract2. */ readGlobalSidequests(homeDir) as AssertionContract2;
  return Object.values(registry.sidequests ?? {}).find(
    (entry) => entry.state === "orphaned" && isRuntimeString(entry.path) && path.resolve(entry.path) === resolved,
  );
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
