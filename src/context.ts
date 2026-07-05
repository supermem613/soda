import path from "node:path";
import { clonePrefixFor, findRepoRoot, repoWorkspaceDir, ensureSdExcluded } from "./workspace/paths.js";
import { worktreeName, readHeadDirect, mainGitDir } from "./git/head.js";
import { firstCommit, originUrl } from "./git/plumbing.js";
import { ensureRepoBootstrapped, readMeta } from "./workspace/repoMeta.js";
import { reconcile, type ReconcileReport } from "./reconcile/index.js";
import { autoDiscoverPending } from "./reconcile/autoDiscovery.js";
import { retireConsumedOpened, type StaleOpenedRepairResult } from "./reconcile/selfHeal.js";
import { productionHost } from "./platform/host.js";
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
  homeDir: string;
  reconcileReport: ReconcileReport;
  staleOpenedRepair: StaleOpenedRepairResult;
}

/**
 * Whether the named remote is usable without asking the user to configure one.
 * Any non-origin remote is taken as given. origin counts only when the repo
 * actually has an origin url. The url was read once when the context was built
 * and stored on ctx.meta.originUrl, so callers reuse it here instead of
 * re-spawning git config remote.origin.url on every sync, pull, and push.
 */
export function hasConfiguredOrigin(ctx: SdContext, remote: string): boolean {
  return remote !== "origin" || ctx.meta.originUrl !== null;
}

export interface BuildContextOpts {
  cwd: string;
  globals: SdGlobalOpts;
  mutate?: boolean;
}

export async function buildContext(opts: BuildContextOpts): Promise<SdContext> {
  const mutate = opts.mutate !== false;
  const repoRoot = findRepoRoot(opts.globals.workingDir ?? opts.cwd);
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);

  if (mutate) {
    // Keep the in-repo workspace out of git from the very first mutating command.
    ensureSdExcluded(repoRoot);
  }

  // First-run cost: one git rev-list to capture firstCommitSha; one git config
  // to read remote.origin.url. Cached in meta.json after first bootstrap.
  const firstCommitSha = firstCommit(repoRoot);
  const url = originUrl(repoRoot);

  // Read-only commands must never mutate the workspace: no `.sd` creation, no
  // git interlock install, no bootstrap writes. A missing or stale workspace is
  // surfaced by `sd doctor` (and repaired by `sd doctor --fix`), never silently
  // created on a read. Mutating commands bootstrap eagerly so first-write state
  // is always correct.
  const meta = mutate
    ? await ensureRepoBootstrapped({
      repoRoot,
      workspaceDir,
      wtName,
      firstCommitSha,
      originUrl: url,
    })
    : readMeta(workspaceDir) ?? {
      version: 1,
      repoId: clonePrefixFor(firstCommitSha, repoRoot),
      repoPath: repoRoot,
      originUrl: url,
      firstCommitSha,
      createdAt: new Date(0).toISOString(),
      lastUsed: new Date(0).toISOString(),
      clonePrefix: clonePrefixFor(firstCommitSha, repoRoot),
    };

  const head = readHeadDirect(repoRoot);
  const reconcileReport = mutate
    ? await reconcile(workspaceDir, wtName, repoRoot)
    : { drift: "none" as const, before: head.sha ?? null, after: head.sha ?? null, message: null };

  // Self-heal: retire any opened entry whose change is already fully in HEAD so
  // it does not linger as a phantom open. Most importantly this recovers a
  // `sd submit` that crashed between its durable commit and its pending cleanup.
  // It is self-gating: a clean workspace short-circuits before any lock or git
  // spawn, and a live submit is deferred to so we never race its cleanup window.
  const staleOpenedRepair = mutate
    ? await retireConsumedOpened(workspaceDir, wtName, repoRoot)
    : { removed: [], retained: [] };

  if (mutate) {
    // Auto-discovery: walk git status and mirror working-tree changes into
    // the workspace's default changelist. Explicit user-promised entries
    // are preserved across reconciles.
    await autoDiscoverPending(workspaceDir, wtName, repoRoot);
  }

  return {
    repoRoot,
    workspaceDir,
    wtName,
    meta,
    globals: opts.globals,
    homeDir: (opts.globals.host ?? productionHost).homeDir(),
    reconcileReport,
    staleOpenedRepair,
  };
}

export function emitDriftWarning(ctx: SdContext): void {
  if (ctx.reconcileReport.message) {
    process.stderr.write(`${ctx.reconcileReport.message}\n`);
  }
}

/**
 * Context for sidequest verbs that must run with NO repo requirement
 * (`list`/`path`/`abandon`). They operate on the global sidequest registry and
 * each entry's `repoRoot` backlink, so the cwd repo is optional. When the cwd IS
 * inside a repo, `mainRepoRoot`/`wtName` let `list` scope to that repo, matching
 * the in-repo behavior callers already expect.
 */
export interface GlobalCtx {
  cwd: string;
  globals: SdGlobalOpts;
  repoRoot: string | null;
  mainRepoRoot: string | null;
  wtName: string | null;
  homeDir: string;
}

export function buildGlobalContext(opts: BuildContextOpts): GlobalCtx {
  const cwd = opts.globals.workingDir ?? opts.cwd;
  let repoRoot: string | null = null;
  let mainRepoRoot: string | null = null;
  let wtName: string | null = null;
  try {
    repoRoot = findRepoRoot(cwd);
    mainRepoRoot = path.dirname(mainGitDir(repoRoot));
    wtName = worktreeName(repoRoot);
  } catch {
    // Outside any repo: the global verbs run purely off the global registry.
    repoRoot = null;
  }
  return { cwd, globals: opts.globals, repoRoot, mainRepoRoot, wtName, homeDir: (opts.globals.host ?? productionHost).homeDir() };
}
