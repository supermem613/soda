import path from "node:path";
import { mutateGlobalSidequests, readGlobalSidequests } from "../workspace/globalSidequests.js";
import { sameRepoIdentity, tryRepoIdentity, type RepoIdentity } from "../workspace/repoIdentity.js";

export interface SidequestIdentityCandidate {
  entryName: string;
  identity: string;
}

export interface SidequestIdentityBackfill {
  backfilled: string[];
}

// A sidequest entry is matched to the repo you are in by its canonical
// repoIdentity, never by the raw repoRoot path. An entry written before that
// field existed carries only the repoRoot backlink, so identity-scoped
// resolution silently drops it and `sd sidequest` cannot see it. Resolving the
// identity from the entry's own repoRoot is the durable repair.
function resolveIdentity(repoRoot: string): RepoIdentity | null {
  try {
    return tryRepoIdentity(repoRoot);
  } catch {
    return null;
  }
}

/**
 * Active or finishing sidequest entries that carry no `repoIdentity` yet and
 * whose own `repoRoot` resolves to the SAME clone identity as `repoRoot`. These
 * are the entries the current repo can safely heal: the backfilled value is
 * computed from each entry's repoRoot, so it is the identity the entry would
 * have been born with. Entries whose repoRoot no longer resolves to an identity
 * are left untouched rather than guessed.
 */
export function auditSidequestIdentity(homeDir: string | undefined, repoRoot: string): SidequestIdentityCandidate[] {
  const hereIdentity = resolveIdentity(repoRoot);
  if (!hereIdentity) {
    return [];
  }
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return [];
  }
  const candidates: SidequestIdentityCandidate[] = [];
  for (const entry of Object.values(registry.sidequests)) {
    if (entry.state !== "active" && entry.state !== "finishing") {
      continue;
    }
    if (entry.repoIdentity !== undefined) {
      continue;
    }
    const entryIdentity = resolveIdentity(path.resolve(entry.repoRoot));
    if (entryIdentity && sameRepoIdentity(entryIdentity, hereIdentity)) {
      candidates.push({ entryName: entry.name, identity: String(entryIdentity) });
    }
  }
  return candidates.sort((a, b) => a.entryName.localeCompare(b.entryName));
}

/**
 * Backfill the missing `repoIdentity` on every entry `auditSidequestIdentity`
 * reports for this repo, so `sd sidequest` resolution stops hiding them. Writes
 * only the identity computed from each entry's own repoRoot, and only when the
 * field is still absent, so it never overwrites an existing identity.
 */
export async function repairSidequestIdentity(homeDir: string | undefined, repoRoot: string): Promise<SidequestIdentityBackfill> {
  const candidates = auditSidequestIdentity(homeDir, repoRoot);
  if (candidates.length === 0) {
    return { backfilled: [] };
  }
  const identityByName = new Map(candidates.map((candidate) => [candidate.entryName, candidate.identity]));
  await mutateGlobalSidequests(homeDir, (registry) => {
    for (const [name, identity] of identityByName) {
      const entry = registry.sidequests[name];
      if (entry && entry.repoIdentity === undefined) {
        entry.repoIdentity = identity;
      }
    }
  });
  return { backfilled: [...identityByName.keys()].sort((a, b) => a.localeCompare(b)) };
}
