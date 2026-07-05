import { withLock } from "./locks.js";
import { clonePrefixFor, ensureRepoLayout, repoWorkspaceDir } from "./paths.js";
import { ensureRepoIdentity } from "./repoIdentity.js";
import { readMeta, writeMeta } from "./repoMeta.js";
import { installGitInterlock, inspectGitInterlock } from "../git/interlock.js";
import { firstCommit, originUrl } from "../git/plumbing.js";
import { worktreeName } from "../git/head.js";
import type { RepoMeta } from "../domain/types.js";

/**
 * The single mechanism that creates or adopts a soda workspace. `sd init` calls
 * it directly; `sd clone`/`sd connect` call it as their explicit final step; and
 * `sd doctor --fix` reuses it so adoption has exactly one codepath. It is
 * idempotent: on an already-initialized repo it returns the existing meta
 * unchanged, mints no new identity, and does not reinstall a healthy interlock.
 *
 * Concurrency is serialized by the workspace lock, so two callers initializing
 * the same repo cannot half-create it. The durable id is minted before the rest
 * of the layout so a crash never leaves a `.sd` that carries hooks or meta
 * without the repo-id that every later command requires.
 */
export async function initializeOrAdopt(repoRoot: string): Promise<RepoMeta> {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const firstCommitSha = firstCommit(repoRoot);
  const url = originUrl(repoRoot);
  return withLock(workspaceDir, async () => {
    ensureRepoIdentity(repoRoot);
    ensureRepoLayout(workspaceDir, wtName);

    let meta = readMeta(workspaceDir);
    if (!meta) {
      const prefix = clonePrefixFor(firstCommitSha, repoRoot);
      const now = new Date().toISOString();
      meta = {
        version: 1,
        repoId: prefix,
        repoPath: repoRoot,
        originUrl: url,
        firstCommitSha,
        createdAt: now,
        lastUsed: now,
        clonePrefix: prefix,
      };
      writeMeta(workspaceDir, meta);
    }

    if (!inspectGitInterlock(repoRoot).healthy) {
      installGitInterlock(repoRoot);
    }
    return meta;
  });
}
