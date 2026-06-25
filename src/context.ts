import { findRepoRoot, repoWorkspaceDir, ensureSdExcluded } from "./workspace/paths.js";
import { worktreeName, readHeadDirect } from "./git/head.js";
import { firstCommit, originUrl } from "./git/plumbing.js";
import { ensureRepoBootstrapped } from "./workspace/repoMeta.js";
import { reconcile, type ReconcileReport } from "./reconcile/index.js";
import { autoDiscoverPending } from "./reconcile/autoDiscovery.js";
import { retireConsumedOpened } from "./reconcile/selfHeal.js";
import type { RepoMeta, SdGlobalOpts } from "./domain/types.js";

/**
 * Per-invocation runtime context. Built once at the top of every command:
 *  1. find repo root via pure fs walk
 *  2. resolve the in-repo workspace dir (`<root>/.sd`)
 *  3. bootstrap `<root>/.sd/` on first run and exclude it from git
 *  4. run lazy D8 reconciliation
 *
 * Steps 1-3 are pure-fs (no git spawn). Step 4 is zero-spawn on the happy
 * path. Any drift triggers one or two extra git spawns to classify.
 */
export interface SdContext {
  repoRoot: string;
  workspaceDir: string;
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
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);

  // Keep the in-repo workspace out of git from the very first command.
  ensureSdExcluded(repoRoot);

  // First-run cost: one git rev-list to capture firstCommitSha; one git config
  // to read remote.origin.url. Cached in meta.json after first bootstrap.
  const firstCommitSha = firstCommit(repoRoot);
  const url = originUrl(repoRoot);

  const meta = await ensureRepoBootstrapped({
    repoRoot,
    workspaceDir,
    wtName,
    firstCommitSha,
    originUrl: url,
  });

  const reconcileReport = await reconcile(workspaceDir, wtName, repoRoot);

  // Auto-discovery: walk git status and mirror working-tree changes into
  // the workspace's default changelist. This is the ONLY mode — there is no
  // opt-out flag. Explicit user-promised entries (auto !== true, or in any
  // numbered CL) are preserved across reconciles.
  await autoDiscoverPending(workspaceDir, wtName, repoRoot);

  // Self-heal: retire any opened entry whose change is already fully in HEAD so
  // it does not linger as a phantom open. Most importantly this recovers a
  // `sd submit` that crashed between its durable commit and its pending cleanup.
  // It is self-gating: a clean workspace short-circuits before any lock or git
  // spawn, and a live submit is deferred to so we never race its cleanup window.
  await retireConsumedOpened(workspaceDir, wtName, repoRoot);

  // Touch readHeadDirect once early so any malformed HEAD blows up here with
  // a clean error rather than mid-command.
  readHeadDirect(repoRoot);

  return {
    repoRoot,
    workspaceDir,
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
