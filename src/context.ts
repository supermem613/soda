import path from "node:path";
import { inspectGitInterlock, installGitInterlock } from "./git/interlock.js";
import { findRepoRoot, repoWorkspaceDir, ensureSdExcluded, ensureRepoLayout } from "./workspace/paths.js";
import { worktreeName, readHeadDirect, mainGitDir } from "./git/head.js";
import { readMeta } from "./workspace/repoMeta.js";
import { notInitialized, SodaError } from "./errors.js";
import { reconcile, type ReconcileReport } from "./reconcile/index.js";
import { autoDiscoverPending, autoDiscoverUnknownPending } from "./reconcile/autoDiscovery.js";
import { refreshStaleCheckout, type StaleCheckoutResult } from "./reconcile/staleCheckout.js";
import { retireConsumedOpened, type StaleOpenedRepairResult } from "./reconcile/selfHeal.js";
import { productionHost } from "./platform/host.js";
import type { RepoMeta, SdGlobalOpts } from "./domain/types.js";
import { findIncompleteUnsubmitTransactions } from "./workspace/unsubmitTransaction.js";
import { assertNoOwnershipTransition, readPending } from "./workspace/pending.js";
import { carryJournalExists } from "./workspace/carryJournal.js";

/**
 * Per-invocation runtime context. Built once at the top of every command:
 *  1. find repo root via pure fs walk
 *  2. resolve the in-repo workspace dir (`<root>/.sd`)
 *  3. load meta (the runner gate proves the workspace already exists)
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
  staleCheckoutRefresh: StaleCheckoutResult;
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
  refreshStaleCheckout?: boolean;
  knownOpenedTargets?: {
    mode: "discovered-unknown-worktree-changes";
    staleOpenedMode: "scoped-known-opened-targets";
    targetCount: number;
  };
  staleOpenedWorkspacePaths?: string[];
  unsubmitRecoveryAccess?: "current-worktree" | "all-worktrees";
  ownershipRecoveryAccess?: "inspect" | { command: string; args: string[] };
}

export function assertUnsubmitRecoveryAccess(
  workspaceDir: string,
  wtName: string,
  access?: BuildContextOpts["unsubmitRecoveryAccess"],
): void {
  const incompleteUnsubmits = findIncompleteUnsubmitTransactions(workspaceDir);
  const blocked = access === "all-worktrees"
    ? undefined
    : incompleteUnsubmits.find(({ worktree }) =>
      access !== "current-worktree" || worktree !== wtName);
  if (blocked) {
    throw new SodaError({
      sdMessage: `soda: unsubmit operation ${blocked.transaction.operationId} is incomplete in worktree ${blocked.worktree} at phase ${blocked.transaction.phase}.`,
      hint: "Run 'sd recovery scan' to inspect it, then run 'sd unsubmit' to resume.",
    });
  }
}

export async function buildContext(opts: BuildContextOpts): Promise<SdContext> {
  const repoRoot = findRepoRoot(opts.globals.workingDir ?? opts.cwd);
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);

  // The runner-level gate (assertInitialized) proves the workspace exists before
  // buildContext runs, so this only LOADS meta and never creates `.sd`. A null
  // here means the workspace was torn out mid-command: fail loud rather than
  // silently recreate it. Workspace creation lives solely in initializeOrAdopt.
  const meta = readMeta(workspaceDir);
  if (!meta) {
    throw notInitialized(repoRoot);
  }
  assertUnsubmitRecoveryAccess(workspaceDir, wtName, opts.unsubmitRecoveryAccess);
  const pending = opts.ownershipRecoveryAccess === "inspect" ? null : readPending(workspaceDir, wtName);
  const transition = pending?.transition;
  if (pending !== null && transition !== undefined) {
    const access = opts.ownershipRecoveryAccess;
    if (access === undefined || access === "inspect" || access.command !== transition.command ||
      JSON.stringify(access.args) !== JSON.stringify(transition.args)) {
      assertNoOwnershipTransition(pending);
    }
  }
  const recovery = transition !== undefined || carryJournalExists(workspaceDir, wtName) ||
    opts.ownershipRecoveryAccess === "inspect";
  const mutate = opts.mutate !== false && !recovery;

  if (mutate) {
    // Keep the in-repo workspace out of git, and ensure THIS worktree's layout
    // dir exists (a freshly added linked worktree starts without one). Neither
    // creates the workspace nor mints identity.
    ensureSdExcluded(repoRoot);
    ensureRepoLayout(workspaceDir, wtName);
  }

  // Husky prepare and git -c can steal core.hooksPath between sd invocations.
  // Re-point on every workspace entry, including read commands.
  const interlock = inspectGitInterlock(repoRoot);
  if (!recovery && !interlock.healthy && !interlock.developerDisabled) {
    installGitInterlock(repoRoot);
  }

  const head = readHeadDirect(repoRoot);
  // Sync an origin worktree whose ref a from-inside sidequest finish advanced
  // out of band. Runs for read commands too: the marker means the files on disk
  // still lag HEAD, so even `sd opened`/`sd diff` would otherwise report the
  // wrong content. Self-gating: a state.json with no marker returns at once.
  // Must run BEFORE reconcile so drift is classified against the synced worktree.
  const staleCheckoutRefresh = recovery || opts.refreshStaleCheckout === false
    ? { refreshed: false as const }
    : await refreshStaleCheckout(workspaceDir, wtName, repoRoot);
  const reconcileReport = mutate
    ? await reconcile(workspaceDir, wtName, repoRoot)
    : { drift: "none" as const, before: head.sha ?? null, after: head.sha ?? null, message: null };

  // Self-heal: retire any opened entry whose change is already fully in HEAD so
  // it does not linger as a phantom open. Most importantly this recovers a
  // `sd submit` that crashed between its durable commit and its pending cleanup.
  // It is self-gating: a clean workspace short-circuits before any lock or git
  // spawn, and a live submit is deferred to so we never race its cleanup window.
  const staleOpenedRepair = mutate
    ? await retireConsumedOpened(workspaceDir, wtName, repoRoot, opts.staleOpenedWorkspacePaths)
    : { removed: [], retained: [] };

  if (mutate) {
    // Auto-discovery: walk git status and mirror working-tree changes into
    // the workspace's default changelist. Explicit user-promised entries
    // are preserved across reconciles.
    if (opts.knownOpenedTargets) {
      await autoDiscoverUnknownPending(workspaceDir, wtName, repoRoot);
      opts.globals.perf?.recordEvent("runtime:auto-discovery", opts.knownOpenedTargets);
    } else {
      await autoDiscoverPending(workspaceDir, wtName, repoRoot);
    }
    // The undo before-snapshot was written at begin, ahead of everything above.
    // Settle it now that reconcile and auto-discovery have mirrored raw worktree
    // changes into pending, so the snapshot covers the same state a later
    // undo/redo reconstructs. This must run before the command mutates anything.
    opts.globals.undoWorktreeRecorder?.settle();
  }

  return {
    repoRoot,
    workspaceDir,
    wtName,
    meta,
    globals: opts.globals,
    homeDir: (opts.globals.host ?? productionHost).homeDir(),
    staleCheckoutRefresh,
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
 * (`list`/`path`/`abandon`/`diagnose`/`recover`/`reclaim`). They operate on the
 * global sidequest registry and each entry's `repoRoot` backlink, so the cwd repo
 * is optional. When the cwd IS inside a repo, `mainRepoRoot`/`wtName` let
 * `list`/`diagnose`/`reclaim` scope to that repo, matching the in-repo behavior
 * callers already expect.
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
