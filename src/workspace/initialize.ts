import { withLock } from "./locks.js";
import { ensureWorkspaceFsParity } from "./fsParity.js";
import { clonePrefixFor, ensureRepoLayout, ensureSdExcluded, repoWorkspaceDir } from "./paths.js";
import { ensureRepoIdentity } from "./repoIdentity.js";
import { readMeta, writeMeta } from "./repoMeta.js";
import { installGitInterlock, inspectGitInterlock } from "../git/interlock.js";
import { firstCommit, originUrl } from "../git/plumbing.js";
import { readRemoteHeadBranchDirect, worktreeName } from "../git/head.js";
import type { RepoMeta } from "../domain/types.js";
import { ConfigResolver } from "../config/resolver.js";
import { mutateStreams } from "./streams.js";

export interface InitializeOptions {
  homeDir?: string;
}

/**
 * The single mechanism that creates or adopts a soda workspace. `sd init` calls
 * it directly; `sd clone`/`sd connect` call it as their explicit final step; and
 * `sd doctor fix` reuses it so adoption has exactly one codepath. It is
 * idempotent: on an already-initialized repo it preserves durable identity while
 * refreshing stale live-Git metadata and never reinstalls a healthy interlock.
 *
 * Concurrency is serialized by the workspace lock, so two callers initializing
 * the same repo cannot half-create it. The durable id is minted before the rest
 * of the layout so a crash never leaves a `.sd` that carries hooks or meta
 * without the repo-id that every later command requires.
 */
export async function initializeOrAdopt(repoRoot: string, opts: InitializeOptions = {}): Promise<RepoMeta> {
  ensureSdExcluded(repoRoot);
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const firstCommitSha = firstCommit(repoRoot);
  const url = originUrl(repoRoot);
  const meta = await withLock(workspaceDir, async () => {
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
    } else {
      let changed = false;
      const nextMeta: RepoMeta = { ...meta };
      if (nextMeta.repoPath !== repoRoot) {
        nextMeta.repoPath = repoRoot;
        changed = true;
      }
      if (url !== null && url !== nextMeta.originUrl) {
        // Adopt runs again whenever `sd connect` attaches a remote to an
        // already-initialized repo (init then connect). The cached originUrl on
        // meta backs hasConfiguredOrigin, so it must track the real remote or pull
        // and sync silently short-circuit to up-to-date. Only refresh when git now
        // reports a different non-null url, so a no-remote re-adopt stays untouched.
        nextMeta.originUrl = url;
        changed = true;
      }
      if (firstCommitSha !== null && firstCommitSha !== nextMeta.firstCommitSha) {
        nextMeta.firstCommitSha = firstCommitSha;
        changed = true;
      }
      if (changed) {
        meta = nextMeta;
        writeMeta(workspaceDir, meta);
      }
    }

    if (!inspectGitInterlock(repoRoot).healthy) {
      installGitInterlock(repoRoot);
    }
    await new ConfigResolver({ repoRoot, workspaceDir, homeDir: opts.homeDir }).materializeRepoDefaults(meta.originUrl);
    // After the workspace directory exists: keep /.sd/ excluded and, on Windows,
    // match git's top-level Hidden attribute. Best-effort; doctor reports drift.
    ensureWorkspaceFsParity(repoRoot);
    return meta;
  });
  const defaultBranch = readRemoteHeadBranchDirect(repoRoot);
  if (defaultBranch) {
    await mutateStreams(workspaceDir, (streams) => {
      streams.defaultBranch = defaultBranch;
    });
  }
  return meta;
}
