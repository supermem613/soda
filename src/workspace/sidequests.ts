import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, sidequestsPath } from "./paths.js";
import type { SidequestRegistry } from "../domain/types.js";

const SIDEQUESTS_VERSION = 1 as const;

function emptyRegistry(): SidequestRegistry {
  return { version: SIDEQUESTS_VERSION, sidequests: {} };
}

function writeJsonAtomic(p: string, value: unknown): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

/**
 * Read the sidequest registry. Absent file = no sidequests. A corrupt or
 * higher-version file fails loud rather than silently resetting, so a sidequest's
 * worktree/stream binding is never dropped by an older soda.
 */
export function readSidequests(workspaceDir: string): SidequestRegistry {
  const p = sidequestsPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return emptyRegistry();
  }
  let parsed: Omit<SidequestRegistry, "version"> & { version: number };
  try {
    parsed = JSON.parse(fs.readFileSync(p, "utf8")) as Omit<SidequestRegistry, "version"> & { version: number };
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${(err as Error).message}). ` +
        `Restore from backup or delete it manually to reset; soda will not silently overwrite it.`,
    );
  }
  if (parsed.version !== SIDEQUESTS_VERSION) {
    throw new Error(
      `workspace file ${p} is version ${parsed.version}, but this soda speaks version ${SIDEQUESTS_VERSION}. ` +
        `Upgrade soda; it will not silently drop sidequest bindings it cannot read.`,
    );
  }
  if (!parsed.sidequests) {
    parsed.sidequests = {};
  }
  return parsed as SidequestRegistry;
}

export async function mutateSidequests(
  workspaceDir: string,
  fn: (registry: SidequestRegistry) => SidequestRegistry | void,
): Promise<SidequestRegistry> {
  return withLock(workspaceDir, async () => {
    const cur = readSidequests(workspaceDir);
    const next = fn(cur) ?? cur;
    next.version = SIDEQUESTS_VERSION;
    writeJsonAtomic(sidequestsPath(workspaceDir), next);
    return next;
  });
}
