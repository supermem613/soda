import { findRepoRoot, repoIdFor } from "./sidecar/paths.js";
import { worktreeName, readHeadDirect } from "./git/head.js";
import { firstCommit, originUrl } from "./git/plumbing.js";
import { ensureRepoBootstrapped } from "./sidecar/repoMeta.js";
import { reconcile, type ReconcileReport } from "./reconcile/index.js";
import { autoDiscoverPending } from "./reconcile/autoDiscovery.js";
import type { RepoMeta, SdGlobalOpts } from "./domain/types.js";

/**
 * Per-invocation runtime context. Built once at the top of every command:
 *  1. find repo root via pure fs walk
 *  2. compute repoId
 *  3. bootstrap ~/.sd/repos/<id>/ on first run, with path-move recovery
 *  4. run lazy D8 reconciliation
 *
 * Steps 1-3 are pure-fs (no git spawn). Step 4 is zero-spawn on the happy
 * path. Any drift triggers one or two extra git spawns to classify.
 */
export interface SdContext {
  repoRoot: string;
  repoId: string;
  wtName: string;
  meta: RepoMeta;
  globals: SdGlobalOpts;
  reconcileReport: ReconcileReport;
}

export interface BuildContextOpts {
  cwd: string;
  globals: SdGlobalOpts;
}

export async function buildContext(opts: BuildContextOpts): Promise<SdContext> {
  const repoRoot = findRepoRoot(opts.globals.workingDir ?? opts.cwd);
  const repoId = repoIdFor(repoRoot);
  const wtName = worktreeName(repoRoot);

  // First-run cost: one git rev-list to capture firstCommitSha; one git config
  // to read remote.origin.url. Cached in meta.json after first bootstrap.
  const firstCommitSha = firstCommit(repoRoot);
  const url = originUrl(repoRoot);

  const meta = await ensureRepoBootstrapped({
    repoRoot,
    repoId,
    firstCommitSha,
    originUrl: url,
  });

  const reconcileReport = await reconcile(repoId, wtName, repoRoot);

  // Auto-discovery: walk git status and mirror working-tree changes into
  // the sidecar's default changelist. This is the ONLY mode — there is no
  // opt-out flag. Explicit user-promised entries (auto !== true, or in any
  // numbered CL) are preserved across reconciles.
  await autoDiscoverPending(repoId, wtName, repoRoot);

  // Touch readHeadDirect once early so any malformed HEAD blows up here with
  // a clean error rather than mid-command.
  readHeadDirect(repoRoot);

  return {
    repoRoot,
    repoId,
    wtName,
    meta,
    globals: opts.globals,
    reconcileReport,
  };
}

export function emitDriftWarning(ctx: SdContext): void {
  if (ctx.reconcileReport.message) {
    process.stderr.write(`${ctx.reconcileReport.message}\n`);
  }
}
