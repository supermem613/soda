import { fs } from "../platform/hostFs.js";
import { installGitInterlock } from "../git/interlock.js";
import { withLock } from "./locks.js";
import {
  metaPath,
  ensureRepoLayout,
  clonePrefixFor,
  ensureDir,
} from "./paths.js";
import { ensureRepoIdentity } from "./repoIdentity.js";
import type { RepoMeta } from "../domain/types.js";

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

export function readMeta(workspaceDir: string): RepoMeta | null {
  return readJsonSafe<RepoMeta | null>(metaPath(workspaceDir), null);
}

export function writeMeta(workspaceDir: string, meta: RepoMeta): void {
  ensureDir(workspaceDir);
  writeJsonAtomic(metaPath(workspaceDir), meta);
}

/**
 * Ensure `<repo>/.sd/` exists with a `meta.json`, created on first use. The
 * workspace lives in the repo (sibling of `.git`), so there is no path-move
 * recovery: moving or renaming the repo moves its state with it. Called eagerly
 * at the start of every command after the worktree name is known.
 */
export async function ensureRepoBootstrapped(opts: {
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
  firstCommitSha: string | null;
  originUrl: string | null;
}): Promise<RepoMeta> {
  const { repoRoot, workspaceDir, wtName, firstCommitSha, originUrl } = opts;

  return withLock(workspaceDir, async () => {
    ensureRepoLayout(workspaceDir, wtName);
    installGitInterlock(repoRoot);

    const prefix = clonePrefixFor(firstCommitSha, repoRoot);
    let meta = readMeta(workspaceDir);
    const wasFresh = meta === null;
    const now = new Date().toISOString();
    if (!meta) {
      meta = {
        version: 1,
        repoId: prefix,
        repoPath: repoRoot,
        originUrl,
        firstCommitSha,
        createdAt: now,
        lastUsed: now,
        clonePrefix: prefix,
      };
    } else {
      meta = {
        ...meta,
        repoPath: repoRoot,
        originUrl,
        firstCommitSha: firstCommitSha ?? meta.firstCommitSha,
        clonePrefix: meta.clonePrefix || prefix,
        lastUsed: now,
      };
    }
    writeMeta(workspaceDir, meta);
    if (wasFresh) {
      // Mint the durable repo identity as part of creating the workspace. An
      // existing workspace is never backfilled here; a missing id fails loud and
      // is repaired by `sd doctor --fix`.
      ensureRepoIdentity(repoRoot);
    }
    return meta;
  });
}
