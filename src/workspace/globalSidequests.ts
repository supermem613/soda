import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir } from "./paths.js";
import { profileDir, profileSidequestsRegistryPath } from "../config/paths.js";
import type { LegacySidequestEntry, SidequestRegistry } from "../domain/types.js";
import { isRuntimeString } from "../domain/runtime-type.js";

const SIDEQUESTS_VERSION = 2 as const;

function emptyRegistry(): SidequestRegistry {
  return { version: SIDEQUESTS_VERSION, sidequests: {} };
}

export interface RepoSidequestRemovalItem {
  name: string;
  path: string | null;
  status: "removed";
}

function writeJsonAtomic<TUnparsed>(p: string, value: TUnparsed): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

/**
 * Read the GLOBAL sidequest registry (`~/.sd/sidequests.json`), the single source
 * of truth for every sidequest across every repo. Absent file = no sidequests. A
 * corrupt or higher-version file fails loud rather than silently resetting, so a
 * sidequest's worktree/stream/repo binding is never dropped by an older soda.
 */
export function readGlobalSidequests(homeDir?: string): SidequestRegistry {
  const p = profileSidequestsRegistryPath(homeDir);
  if (!fs.existsSync(p)) {
    return emptyRegistry();
  }
  let parsed: Omit<SidequestRegistry, "version"> & { version: number };
  try {
    parsed = /* SAFETY: asserted as Omit<SidequestRegistry, "version"> & { version: number }. */ JSON.parse(fs.readFileSync(p, "utf8")) as Omit<SidequestRegistry, "version"> & { version: number };
  } catch (err) {
    throw new Error(
      `sidequest registry ${p} is corrupt (${(/* SAFETY: asserted as Error. */ err as Error).message}). ` +
        `Restore from backup or delete it manually to reset; soda will not silently overwrite it.`,
    );
  }
  if (parsed.version !== SIDEQUESTS_VERSION) {
    throw new Error(
      `sidequest registry ${p} is version ${parsed.version}, but this soda speaks version ${SIDEQUESTS_VERSION}. ` +
        `Upgrade soda; it will not silently drop sidequest bindings it cannot read.`,
    );
  }
  if (!parsed.sidequests) {
    parsed.sidequests = {};
  }
  return /* SAFETY: asserted as SidequestRegistry. */ parsed as SidequestRegistry;
}

export async function mutateGlobalSidequests(
  homeDir: string | undefined,
  fn: (registry: SidequestRegistry) => SidequestRegistry | void,
): Promise<SidequestRegistry> {
  const dir = profileDir(homeDir);
  return withLock(dir, async () => {
    const cur = readGlobalSidequests(homeDir);
    const next = fn(cur) ?? cur;
    next.version = SIDEQUESTS_VERSION;
    writeJsonAtomic(profileSidequestsRegistryPath(homeDir), next);
    return next;
  });
}

export async function removeRepoSidequestEntries(homeDir: string | undefined, repoRoot: string): Promise<RepoSidequestRemovalItem[]> {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const removed: RepoSidequestRemovalItem[] = [];
  await mutateGlobalSidequests(homeDir, (registry) => {
    for (const [name, entry] of Object.entries(registry.sidequests ?? {})) {
      const entryRepoRoot = isRuntimeString((/* SAFETY: asserted as { repoRoot?: unknown }. */ entry as { repoRoot?: unknown }).repoRoot)
        ? path.resolve((/* SAFETY: asserted as { repoRoot: string }. */ entry as { repoRoot: string }).repoRoot)
        : null;
      if (entryRepoRoot === resolvedRepoRoot) {
        removed.push({
          name,
          path: isRuntimeString((/* SAFETY: asserted as { path?: unknown }. */ entry as { path?: unknown }).path) ? (/* SAFETY: asserted as { path: string }. */ entry as { path: string }).path : null,
          status: "removed",
        });
        delete registry.sidequests[name];
      }
    }
  });
  return removed;
}

/**
 * Read a legacy v1 per-repo registry at `<repo>/.sd/sidequests.json`. Returns its
 * entries (which lack `repoRoot`) for one-time migration into the global registry,
 * or null when the repo never had one. A future-version per-repo file is left
 * untouched and reported as null so migration never destroys a store it cannot read.
 */
export function readLegacyRepoSidequests(workspaceDir: string): Record<string, LegacySidequestEntry> | null {
  const p = path.join(workspaceDir, "sidequests.json");
  if (!fs.existsSync(p)) {
    return null;
  }
  let parsed: { version?: number; sidequests?: Record<string, LegacySidequestEntry> };
  try {
    parsed = /* SAFETY: asserted as typeof parsed. */ JSON.parse(fs.readFileSync(p, "utf8")) as typeof parsed;
  } catch {
    return null;
  }
  if (parsed.version !== 1 || !parsed.sidequests) {
    return null;
  }
  return parsed.sidequests;
}

/** Path of the retired legacy per-repo registry, so migration can remove it. */
export function legacyRepoSidequestsPath(workspaceDir: string): string {
  return path.join(workspaceDir, "sidequests.json");
}
