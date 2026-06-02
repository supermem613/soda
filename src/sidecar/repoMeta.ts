import fs from "node:fs";
import { withLock } from "./locks.js";
import {
  metaPath,
  repoDir,
  ensureRepoLayout,
  clonePrefix,
  registryPath,
  reposRoot,
  ensureDir,
  sodaHome,
} from "./paths.js";
import { worktreeName } from "../git/head.js";
import type { RepoMeta } from "../domain/types.js";

/**
 * Registry maps firstCommitSha (or path fallback) → repoId so soda can detect
 * path moves and rebind state without prompting.
 */
interface RegistryEntry {
  repoId: string;
  repoPath: string;
  firstCommitSha: string | null;
  lastUsed: string;
}

interface Registry {
  version: 1;
  entries: RegistryEntry[];
}

const EMPTY_REGISTRY: Registry = { version: 1, entries: [] };

function readJsonSafe<T>(p: string, fallback: T): T {
  try {
    if (!fs.existsSync(p)) {
      return fallback;
    }
    return JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch {
    return fallback;
  }
}

function writeJsonAtomic(p: string, value: unknown): void {
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readMeta(repoId: string): RepoMeta | null {
  return readJsonSafe<RepoMeta | null>(metaPath(repoId), null);
}

export function writeMeta(repoId: string, meta: RepoMeta): void {
  ensureDir(repoDir(repoId));
  writeJsonAtomic(metaPath(repoId), meta);
}

export function readRegistry(): Registry {
  return readJsonSafe<Registry>(registryPath(), EMPTY_REGISTRY);
}

export function writeRegistry(reg: Registry): void {
  ensureDir(sodaHome());
  writeJsonAtomic(registryPath(), reg);
}

/**
 * Ensure ~/.sd/repos/<repoId>/ exists with a meta.json. Create on first use.
 * If repo has moved (registry has the same firstCommitSha under a different
 * repoId), rename the old dir to the new repoId.
 * Called eagerly at the start of every command after reconciliation paths
 * have been discovered.
 */
export async function ensureRepoBootstrapped(opts: {
  repoRoot: string;
  repoId: string;
  firstCommitSha: string | null;
  originUrl: string | null;
}): Promise<RepoMeta> {
  const { repoRoot, repoId, firstCommitSha, originUrl } = opts;

  return withLock(sodaHome(), async () => {
    ensureDir(reposRoot());

    // Detect path move: registry has entry with same firstCommitSha but different repoId.
    if (firstCommitSha) {
      const reg = readRegistry();
      const moved = reg.entries.find(
        (e) => e.firstCommitSha === firstCommitSha && e.repoId !== repoId,
      );
      if (moved && fs.existsSync(repoDir(moved.repoId)) && !fs.existsSync(repoDir(repoId))) {
        fs.renameSync(repoDir(moved.repoId), repoDir(repoId));
      }
    }

    const wt = worktreeName(repoRoot);
    ensureRepoLayout(repoId, wt);

    let meta = readMeta(repoId);
    const now = new Date().toISOString();
    if (!meta) {
      meta = {
        version: 1,
        repoId,
        repoPath: repoRoot,
        originUrl,
        firstCommitSha,
        createdAt: now,
        lastUsed: now,
        clonePrefix: clonePrefix(repoId),
      };
    } else {
      meta = { ...meta, repoPath: repoRoot, originUrl, firstCommitSha: firstCommitSha ?? meta.firstCommitSha, lastUsed: now };
    }
    writeMeta(repoId, meta);

    // Update registry
    const reg = readRegistry();
    const idx = reg.entries.findIndex((e) => e.repoId === repoId);
    const entry: RegistryEntry = {
      repoId,
      repoPath: repoRoot,
      firstCommitSha,
      lastUsed: now,
    };
    if (idx >= 0) {
      reg.entries[idx] = entry;
    } else {
      reg.entries.push(entry);
    }
    writeRegistry(reg);

    return meta;
  });
}
