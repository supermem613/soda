import { fs } from "../platform/hostFs.js";
import { assertResolvedChunkOwnership } from "../chunks/preflight.js";
import path from "node:path";
import { createHash, randomUUID } from "node:crypto";
import { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import { findOpenedFile, mutatePending, mutateState, normalizePath, pruneEmptyNamedChangelists, readPending } from "../workspace/pending.js";
import { expandPathArgs, type OpenedRef } from "./pathargs.js";
import { fileNotOpened, SodaError } from "../errors.js";
import { resolveCommit, caseCollidingEntries, dirtyCollisionVariant, lookupBlobsAtBatch, treeDroppingIndexEntry, validateBlobObjectsBatch, type BlobObjectValidation } from "../git/plumbing.js";
import { pal } from "../git/pal.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { updateRefCas } from "../git/refs.js";
import { ConfigResolver } from "../config/resolver.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { resolveHaveBlob, worktreeFormAsync, worktreeFormAsyncValidatedBlob, writeWorktreeBytes } from "../git/materialize.js";
import { revertSubmittedChange } from "./revertChange.js";
import { readHeadBlobAsync } from "../chunks/reconstruct.js";
import { checkpointChangelists, resolveCheckpointOwnership } from "../chunks/ownership.js";
import { readTextOwnershipSnapshot } from "../chunks/store.js";
import { prepareOwnershipConsumption } from "../chunks/consume.js";
import { ownershipPendingRevision, resumeOwnershipOperation, stageOwnershipOperation } from "../chunks/operation.js";
import type { OwnershipTransitionPreparation } from "../chunks/transition.js";
import { writeOwnershipEvidence } from "../chunks/evidence.js";
import { ownershipWorkDigest } from "../chunks/workDigest.js";
import type { PreparedShelfRestoration } from "../workspace/shelfSaveVerify.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import type { OpenedFile, PendingState, SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import { findRepoRoot, pendingPath, repoWorkspaceDir } from "../workspace/paths.js";
import { withLock } from "../workspace/locks.js";
import { createProgressRenderer, type ProgressRenderer } from "../cli/progress.js";
import { getActivePerf } from "../platform/perf.js";

interface RevertPerfStats {
  attemptedPaths: number;
  reverted: number;
  warnings: number;
  errors: number;
}

// The user selected a 30-second cadence for long multi-path restores.
const REVERT_PROGRESS_INTERVAL_MS = 30_000;
const COLLISION_PERF_PREFIX = "revert:collision:";

function withRevertPerfSpan<T>(name: string, work: () => T): T {
  const perf = getActivePerf();
  if (!perf) {
    return work();
  }
  perf.startSpan(name);
  try {
    const result = work();
    perf.endSpan(name, { outcome: "success" });
    return result;
  } catch (error) {
    perf.endSpan(name, { outcome: "error" });
    throw error;
  }
}

async function withRevertPerfSpanAsync<T>(name: string, work: () => Promise<T>): Promise<T> {
  const perf = getActivePerf();
  if (!perf) {
    return work();
  }
  perf.startSpan(name);
  try {
    const result = await work();
    perf.endSpan(name, { outcome: "success" });
    return result;
  } catch (error) {
    perf.endSpan(name, { outcome: "error" });
    throw error;
  }
}

export type RevertProgressOutcome = "success" | "warning" | "error";

export interface RevertProgressReporter {
  start(total: number): void;
  pathCompleted(outcome: RevertProgressOutcome): void;
  finish(): void;
}

export function createRevertProgressReporter(options: {
  renderer: ProgressRenderer;
  now?: () => number;
}): RevertProgressReporter {
  const now = options.now ?? (() => Date.now());
  let started = false;
  let current = 0;
  let total = 0;
  let lastEmittedAt = 0;

  function emit(message: string): void {
    options.renderer.emit({
      command: "revert",
      phase: "restore",
      message,
      current,
      total,
      fraction: total === 0 ? 0 : current / total,
    });
  }

  return {
    start(startTotal: number): void {
      total = startTotal;
      current = 0;
      lastEmittedAt = now();
      started = true;
      emit("restore started");
    },
    pathCompleted(outcome: RevertProgressOutcome): void {
      if (!started) {
        throw new Error("revert progress must start before recording a path");
      }
      current += 1;
      if (now() - lastEmittedAt >= REVERT_PROGRESS_INTERVAL_MS) {
        lastEmittedAt = now();
        emit(`restore ${outcome}`);
      }
    },
    finish(): void {
      if (!started) {
        return;
      }
      emit(current === total ? "restore complete" : "restore incomplete");
      started = false;
    },
  };
}

/**
 * sd revert [-a] [-c <cl>] file... — discard pending changes.
 *
 * Semantics, modeled on canonical SD:
 *   edit    → workspace file is restored byte-exact from the blob recorded
 *             as haveRev at sd-edit time (NOT from current HEAD; that matters
 *             when HEAD has moved since edit).
 *   add     → workspace file is unlinked.
 *   delete  → workspace file is restored from haveRev.
 *   branch/integrate → not yet supported; explicit error, workspace entry
 *             is left in place so user can recover.
 *
 * Failure classification (recovery matters more than blind progress):
 *   - source-read failure (catBlob throws, haveRev invalid)
 *       → DO NOT remove from pending; fail loudly with per-file error.
 *   - destination failure
 *       → LEFT OPEN in pending. Emit a warning record. Revert still exits 0.
 *         The caller is expected to retry or run its own recovery check.
 *         sd shelf save relies on this. It verifies the restored paths itself
 *         and raises its own not-fully-restored error.
 *
 * `-a`           revert every opened file (all CLs).
 * `-a -c <cl>`   revert every opened file in <cl>.
 * `file...`      revert listed files only (each must currently be opened).
 * Mixing `-a` with explicit files is an error.
 */
export function registerRevert(globals: SdGlobalOpts) {
  return async (filesOrArgs: string[] | string, cmdOpts: { c?: string; a?: boolean; f?: boolean }) => {
    const files = Array.isArray(filesOrArgs) ? filesOrArgs : [filesOrArgs];
    const knownTargets = knownOpenedTargets(globals, files, cmdOpts);
    const ownershipRecoveryAccess = { command: "revert", args: revertOperationArgs(files, cmdOpts) };
    return runCommand(
      "revert",
      globals,
      async (ctx) => {
        const progressRenderer = createProgressRenderer({
          err: ctx.globals.host ? { write: (chunk: string) => ctx.globals.host!.err(chunk) } : undefined,
          isTTY: process.stderr.isTTY === true,
          spinnerFrames: [""],
        });
        const progress = createRevertProgressReporter({ renderer: progressRenderer });
        try {
          const perf = ctx.globals.perf;
          if (!perf) {
            return dispatchRevert(ctx, files, cmdOpts, undefined, progress);
          }
          const phaseName = "revert:restore";
          perf.startSpan(phaseName);
          const stats: RevertPerfStats = { attemptedPaths: 0, reverted: 0, warnings: 0, errors: 0 };
          try {
            const result = await dispatchRevert(ctx, files, cmdOpts, stats, progress);
            perf.endSpan(phaseName, { outcome: "success", ...stats });
            return result;
          } catch (error) {
            perf.endSpan(phaseName, { outcome: "error", ...stats });
            throw error;
          }
        } finally {
          progressRenderer.done();
        }
      },
      knownTargets === null
        ? { ownershipRecoveryAccess }
        : {
          ownershipRecoveryAccess,
          knownOpenedTargets: {
            mode: "discovered-unknown-worktree-changes",
            staleOpenedMode: "scoped-known-opened-targets",
            targetCount: knownTargets.length,
          },
          staleOpenedWorkspacePaths: knownTargets,
        },
    );
  };
}

function revertOperationArgs(files: string[], opts: { c?: string; a?: boolean; f?: boolean }): string[] {
  const args: string[] = [];
  if (opts.c !== undefined) {
    args.push("-c", opts.c);
  }
  if (opts.a) {
    args.push("-a");
  }
  if (opts.f) {
    args.push("-f");
  }
  return [...args, "--", ...files];
}

function knownOpenedTargets(
  globals: SdGlobalOpts,
  files: string[],
  cmdOpts: { c?: string; a?: boolean },
): string[] | null {
  if (cmdOpts.a || files.length === 0) {
    return null;
  }
  try {
    const cwd = globals.workingDir ?? process.cwd();
    const repoRoot = findRepoRoot(cwd);
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    const pending = readPending(workspaceDir, wtName);
    const targets = new Map<string, string>();
    for (const file of files) {
      if (file.includes("*") || file.includes("?") || file.endsWith("...")) {
        return null;
      }
      const abs = file.startsWith("//depot/")
        ? path.resolve(repoRoot, depotToRepoRel(file))
        : path.resolve(cwd, file);
      const opened = findOpenedInCl(pending, abs, cmdOpts.c);
      if (!opened) {
        return null;
      }
      targets.set(normalizePath(opened.file.workspacePath), opened.file.workspacePath);
    }
    return [...targets.values()];
  } catch {
    return null;
  }
}

async function dispatchRevert(
  ctx: SdContext,
  filesOrArgs: string[] | string,
  cmdOpts: { c?: string; a?: boolean; f?: boolean },
  perfStats?: RevertPerfStats,
  progress?: RevertProgressReporter,
): Promise<ResultSet | StructuredResult> {
  const files = Array.isArray(filesOrArgs) ? filesOrArgs : [filesOrArgs];
  if (cmdOpts.a || cmdOpts.c) {
    return revertOpenedFiles(ctx, files, cmdOpts, perfStats, progress);
  }

  // Case-collision resolution. A case-insensitive filesystem cannot hold two
  // tracked entries that differ only by case, so one is permanently git-dirty
  // and is not a normal opened file. `-f` resolves it by committing the removal
  // of the colliding index entry. Bulk `-a`/`-c` reverts return above and never
  // reach here, so they can never rewrite HEAD.
  if (files.length === 1) {
    const collisionResolve = maybeResolveCollision(ctx, files[0], cmdOpts);
    if (collisionResolve) {
      const result = await collisionResolve;
      recordRevertPerfResult(perfStats, result);
      return result;
    }
  }

  if (files.length === 1) {
    const target = files[0];
    const pending = readPending(ctx.workspaceDir, ctx.wtName);
    const opened = findOpenedFile(pending, resolveFileArg(target, ctx));
    const pendingCl = pending.changelists[target];
    // File reverts always paid a failed `rev-parse <path>^{commit}` even when the
    // arg was already an opened path. Probe commits only when the token is
    // commit-shaped or names a pending CL, so path operands stay zero-spawn.
    const probeCommit = pendingCl !== undefined || looksLikeCommitId(target);
    const resolvedCommit = probeCommit ? resolveCommit(target, ctx.repoRoot) : null;
    if ((resolvedCommit || pendingCl) && opened) {
      throw new SodaError({
        sdMessage: `soda: ambiguous revert target ${target}; it matches both an opened file and a change.`,
        hint: "Disambiguate by passing a file path or a commit/changelist ID.",
      });
    }
    if (resolvedCommit || pendingCl) {
      const result = await guardedMutation(ctx.workspaceDir, ctx.wtName, "reverting", () =>
        revertSubmittedChange(ctx, target, { f: false }, "revert"),
      );
      recordRevertPerfResult(perfStats, result);
      return result;
    }
  }

  const result = await revertOpenedFiles(ctx, files, cmdOpts, perfStats, progress);
  recordRevertPerfResult(perfStats, result);
  return result;
}

/** True when `token` is worth a commit peel (sha, HEAD, refs/, revwalk sugar). */
function looksLikeCommitId(token: string): boolean {
  if (
    token === "HEAD" ||
    token === "FETCH_HEAD" ||
    token === "ORIG_HEAD" ||
    token === "MERGE_HEAD"
  ) {
    return true;
  }
  if (token.startsWith("refs/")) {
    return true;
  }
  if (/^[0-9a-f]{4,64}$/i.test(token)) {
    return true;
  }
  // HEAD~1, main^2, v1.0^{commit}, branch@{yesterday}
  if (/[~^:@]/.test(token)) {
    return true;
  }
  return false;
}

/**
 * When `target` names one side of a case-only index collision, return the
 * resolution (under `-f`) or throw a loud error naming the resolving command
 * (without `-f`). Returns null when `target` is not part of a collision, so the
 * caller falls through to normal revert handling. Path resolution failures are
 * swallowed to null so a commit-ish or odd argument still reaches the normal
 * path, where it is classified correctly.
 */
function maybeResolveCollision(
  ctx: SdContext,
  target: string,
  cmdOpts: { f?: boolean },
): Promise<ResultSet> | null {
  const collisions = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}detection`,
    () => caseCollidingEntries(ctx.repoRoot),
  );
  if (collisions.length === 0) {
    return null;
  }
  let rel: string;
  try {
    rel = depotToRepoRel(toDepotPath(resolveFileArg(target, ctx), ctx));
  } catch {
    return null;
  }
  const match = collisions.find((c) => c.variants.some((v) => v.path === rel));
  if (!match) {
    return null;
  }
  const dropPath = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}dirty-variant`,
    () => dirtyCollisionVariant(ctx.repoRoot, match),
  );
  if (!cmdOpts.f) {
    throw new SodaError({
      sdMessage: `soda: ${rel} is one side of a case-only collision that a case-insensitive filesystem cannot materialize; a plain revert cannot fix it.`,
      hint: `Resolve it with \`sd revert ${dropPath} -f\`, which commits the removal of the colliding index entry and rewrites HEAD.`,
    });
  }
  return guardedMutation(ctx.workspaceDir, ctx.wtName, "reverting", () => resolveCaseCollision(ctx, dropPath));
}

/**
 * Resolve a case-only index collision by committing the removal of the dirty
 * variant and moving the branch (or stream) ref forward. The new tree is built
 * from HEAD in a scratch index so the commit content is deterministic; the live
 * index is then resynced to the new HEAD. The worktree file is never touched,
 * because the surviving variant already matches the single physical file.
 */
async function resolveCaseCollision(ctx: SdContext, dropPath: string): Promise<ResultSet> {
  const head = readHeadDirect(ctx.repoRoot);
  if (!head.sha) {
    throw new SodaError({ sdMessage: "soda: cannot resolve a case collision with no commits in the repository." });
  }
  const headSha = head.sha;
  const tree = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}tree-build`,
    () => treeDroppingIndexEntry(ctx.repoRoot, headSha, dropPath),
  );

  const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const message = `sd revert -f: drop case-only index collision ${dropPath}`;
  const ct = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}commit-tree`,
    () => pal.commit.commitTree(resolver.gitConfigArgs(), tree, message, [headSha], { cwd: ctx.repoRoot }),
  );
  if (ct.status !== 0) {
    throw new Error(`commit-tree: ${ct.stderr}`);
  }
  const newSha = ct.stdout.trim();

  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await withRevertPerfSpanAsync(`${COLLISION_PERF_PREFIX}state-update`, () =>
      mutateStreams(ctx.workspaceDir, (state) => {
        if (state.current[ctx.wtName] === undefined) {
          state.current[ctx.wtName] = DEFAULT_STREAM;
        }
      }),
    );
  }
  const stream = currentStream(streams, ctx.wtName);
  const onStream = stream !== DEFAULT_STREAM;

  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot resolve a case collision on detached HEAD.",
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream switch <name>'.",
    });
  }

  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref!;
  const targetLabel = onStream ? `stream ${stream}` : targetRef.replace(/^refs\/heads\//, "");
  withRevertPerfSpan(`${COLLISION_PERF_PREFIX}ref-update`, () => {
    const curHeadOnRef = pal.history.revParse(targetRef, ctx.repoRoot);
    if (curHeadOnRef !== headSha) {
      throw new SodaError({
        sdMessage: `soda: ${targetLabel} moved during revert (now ${curHeadOnRef}; was ${headSha}). Sync and try again.`,
      });
    }
    updateRefCas(targetRef, newSha, headSha, ctx.repoRoot);

    if (onStream) {
      const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
      if (mv.status !== 0) {
        throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
      }
    }
  });

  await withRevertPerfSpanAsync(`${COLLISION_PERF_PREFIX}state-update`, async () => {
    await mutateState(ctx.workspaceDir, ctx.wtName, (state) => {
      state.lastKnownHEAD = newSha;
      state.lastReconcileAt = new Date().toISOString();
    });

    if (onStream) {
      await mutateStreams(ctx.workspaceDir, (state) => {
        if (state.streams[stream]) {
          state.streams[stream].tip = newSha;
        }
      });
    }
  });

  withRevertPerfSpan(`${COLLISION_PERF_PREFIX}index-resync`, () => {
    const indexResync = pal.index.updateIndexForceRemovePathspec(dropPath, { cwd: ctx.repoRoot });
    if (indexResync.status !== 0) {
      throw new Error(`git update-index --force-remove -- ${dropPath} failed: ${indexResync.stderr.trim()}`);
    }
  });

  const rs = new ResultSet("revert");
  rs.addRecord(
    [
      { tag: "path", value: dropPath },
      { tag: "action", value: "resolved" },
      { tag: "commit", value: newSha },
    ],
    `${dropPath} - resolved case-only collision; HEAD rewritten to ${newSha}`,
  );
  return rs;
}

/**
 * Revert opened files under the carry guard. The guard lives HERE, not at the
 * CLI entrypoint, so every caller (the `sd revert` command and VDiff's revertCl
 * action) is covered: an interrupted pull would otherwise let a revert clear the
 * pending entry and restore base bytes, and the next pull would resurrect the
 * reverted work from the stale journal.
 */
export async function revertOpenedFiles(
  ctx: SdContext,
  files: string[],
  cmdOpts: { c?: string; a?: boolean },
  perfStats?: RevertPerfStats,
  progress?: RevertProgressReporter,
  source?: Pick<PreparedShelfRestoration, "pendingRevision" | "workDigests">,
): Promise<ResultSet> {
  try {
    return await guardedMutation(ctx.workspaceDir, ctx.wtName, "reverting", () =>
      revertOpenedFilesInner(ctx, files, cmdOpts, perfStats, progress, source),
    );
  } finally {
    progress?.finish();
  }
}

async function revertOpenedFilesInner(
  ctx: SdContext,
  files: string[],
  cmdOpts: { c?: string; a?: boolean },
  perfStats?: RevertPerfStats,
  progress?: RevertProgressReporter,
  source?: Pick<PreparedShelfRestoration, "pendingRevision" | "workDigests">,
): Promise<ResultSet> {
  const filterCl = cmdOpts.c;
  const all = !!cmdOpts.a;

  if (!all && files.length === 0) {
    throw new SodaError({ sdMessage: "Usage: revert [-a] [-c changelist#] files..." });
  }
  if (all && files.length > 0) {
    throw new SodaError({ sdMessage: "Usage: -a and file arguments are mutually exclusive." });
  }

  const rs = new ResultSet("revert");
  const restoreErrors: string[] = [];

  await withLock(ctx.workspaceDir, async () => {
    if (source !== undefined) {
      const revision = createHash("sha256").update(fs.readFileSync(pendingPath(ctx.workspaceDir, ctx.wtName))).digest("hex");
      if (revision !== source.pendingRevision) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: "Shelf ownership changed after the archive was prepared." });
      }
      for (const [file, digest] of source.workDigests) {
        if (await ownershipWorkDigest(file) !== digest) {
          throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Shelf working image changed: ${file}.` });
        }
      }
    }
    const state = readPending(ctx.workspaceDir, ctx.wtName);
    if (state.transition !== undefined) {
      const transition = state.transition;
      await resumeOwnershipOperation(ctx, {
        operationId: transition.operationId, command: "revert", args: revertOperationArgs(files, cmdOpts),
      });
      for (const file of transition.files) {
        for (const cl of file.beforeOwners.filter((owner) => !file.afterOwners.includes(owner))) {
          rs.addRecord([{ tag: "path", value: file.path }, { tag: "action", value: "reverted" }, { tag: "cl", value: cl }]);
        }
      }
      return;
    }
    const targets: { cl: string; file: OpenedFile }[] = [];

    if (all) {
      for (const [cl, ch] of Object.entries(state.changelists)) {
        if (filterCl && cl !== filterCl) {
          continue;
        }
        for (const f of ch.files) {
          targets.push({ cl, file: f });
        }
      }
    } else {
      // Explicit file args. Expand wildcards against the opened set scoped to -c when present.
      const opened: OpenedRef[] = [];
      for (const [cl, ch] of Object.entries(state.changelists)) {
        if (filterCl && cl !== filterCl) {
          continue;
        }
        for (const f of ch.files) {
          opened.push({ rel: depotToRepoRel(f.depotPath), abs: f.workspacePath });
        }
      }
      const { expanded, unmatched } = expandPathArgs(files, opened, ctx.globals.workingDir ?? process.cwd());
      if (unmatched.length > 0) {
        throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
      }

      const seen = new Set<string>();
      for (const arg of expanded) {
        const abs = resolveFileArg(arg, ctx);
        const key = normalizePath(abs);
        if (seen.has(key)) {
          continue;
        }
        seen.add(key);

        const opened = findOpenedInCl(state, abs, filterCl);
        if (!opened) {
          throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
        }
        if (filterCl && opened.cl !== filterCl) {
          throw new SodaError({
            sdMessage: `${toDepotPath(abs, ctx)} - is opened in change ${opened.cl}, not ${filterCl}.`,
          });
        }
        targets.push(opened);
      }
    }

    assertResolvedChunkOwnership(ctx.repoRoot, state, targets.map((target) => target.file), filterCl);
    if (targets.some(({ file }) => state.ownership?.[file.depotPath] !== undefined)) {
      await revertOwnershipTargets(ctx, state, targets, revertOperationArgs(files, cmdOpts), source);
      for (const target of targets) {
        rs.addRecord([
          { tag: "path", value: depotToRepoRel(target.file.depotPath) },
          { tag: "action", value: "reverted" }, { tag: "cl", value: target.cl }, { tag: "was", value: target.file.action },
        ]);
      }
      if (perfStats) {
        perfStats.attemptedPaths = targets.length;
        perfStats.reverted = targets.length;
      }
      return;
    }

    await mutatePending(ctx.workspaceDir, ctx.wtName, async (state) => {
    const removeFromPending = new Set<string>();
    const warnings: string[] = [];
    const successes: { cl: string; file: OpenedFile }[] = [];

    for (const target of targets) {
      const rel = path.relative(ctx.repoRoot, target.file.workspacePath).split(path.sep).join("/");
      ctx.globals.undoWorktreeRecorder?.record(rel);
    }
    if (perfStats) {
      perfStats.attemptedPaths = targets.length;
    }
    const activeProgress = progress && targets.length > 1 ? progress : undefined;
    activeProgress?.start(targets.length);

    // Resolve every target's HEAD blob in one spawn. Each restore otherwise
    // re-reads and re-hashes HEAD just to confirm the bytes it already wrote,
    // which costs three spawns per file.
    const headShaByRel = lookupBlobsAtBatch(
      "HEAD",
      targets.map((t) => path.relative(ctx.repoRoot, t.file.workspacePath).split(path.sep).join("/")),
      ctx.repoRoot,
    );
    const knownBlobIds = new Set(
      [...headShaByRel.values()].filter((blobSha): blobSha is string => blobSha !== null),
    );
    const restorePlanByTarget = prepareRestoreBlobPlan(targets, state, ctx.repoRoot, knownBlobIds);

    for (const t of targets) {
      if (source !== undefined && await ownershipWorkDigest(t.file.workspacePath) !== source.workDigests.get(t.file.workspacePath)) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Shelf working image changed: ${t.file.workspacePath}.` });
      }
      const outcome = await applyRestore(t.file, ctx.repoRoot, headShaByRel, restorePlanByTarget.get(restoreTargetKey(t.cl, t.file)));
      if (outcome.removeFromPending) {
        removeFromPending.add(`${t.cl}::${normalizePath(t.file.workspacePath)}`);
        successes.push(t);
        if (perfStats) {
          perfStats.reverted += 1;
        }
      }
      if (outcome.warning) {
        warnings.push(`${t.file.depotPath}: ${outcome.warning}`);
        if (perfStats) {
          perfStats.warnings += 1;
        }
      }
      if (outcome.error) {
        restoreErrors.push(`${t.file.depotPath}: ${outcome.error}`);
        if (perfStats) {
          perfStats.errors += 1;
        }
      }
      if (outcome.staleHead) {
        warnings.push(`${t.file.depotPath}: restored content differs from HEAD; file may be assigned by auto-discovery`);
        if (perfStats) {
          perfStats.warnings += 1;
        }
      }
      activeProgress?.pathCompleted(
        outcome.error ? "error" : outcome.warning || outcome.staleHead ? "warning" : "success",
      );
    }

    for (const [cl, ch] of Object.entries(state.changelists)) {
      const kept = ch.files.filter(
        (f) => !removeFromPending.has(`${cl}::${normalizePath(f.workspacePath)}`),
      );
      // updatedAt records when this changelist last changed. Stamping one the
      // revert never touched would misreport it as edited.
      if (kept.length !== ch.files.length) {
        ch.files = kept;
        ch.updatedAt = new Date().toISOString();
      }
    }

    pruneEmptyNamedChangelists(state);

    if (!state.changelists[DEFAULT_CL]) {
      const now = new Date().toISOString();
      state.changelists[DEFAULT_CL] = {
        description: "",
        files: [],
        createdAt: now,
        updatedAt: now,
      };
    }

    for (const t of successes) {
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(t.file.depotPath) },
          { tag: "action", value: "reverted" },
          { tag: "cl", value: t.cl },
          { tag: "was", value: t.file.action },
        ],
        `${t.file.depotPath}#${t.file.haveRev === "0" ? "none" : "have"} - was ${t.file.action}, reverted`,
      );
    }
    for (const w of warnings) {
      rs.addRecord([{ tag: "warning", value: w }], `warning: ${w}`);
    }
    for (const entry of restoreErrors) {
      rs.addRecord([{ tag: "error", value: entry }], `error: ${entry}`);
    }
    });
  });
  if (restoreErrors.length > 0) {
    throw new SodaError({
      sdMessage: `soda: revert could not restore ${restoreErrors.length} path(s): ${restoreErrors.join("; ")}`,
      hint: "The listed paths are still open and the worktree does not match HEAD.",
    });
  }
  return rs;
}

async function revertOwnershipTargets(
  ctx: SdContext,
  state: PendingState,
  targets: { cl: string; file: OpenedFile }[],
  args: string[],
  source?: Pick<PreparedShelfRestoration, "pendingRevision" | "workDigests">,
): Promise<void> {
  const sourcePending = createHash("sha256").update(fs.readFileSync(pendingPath(ctx.workspaceDir, ctx.wtName))).digest("hex");
  const head = readHeadDirect(ctx.repoRoot);
  const paths = new Map<string, { file: OpenedFile; selected: Set<string> }>();
  for (const { cl, file } of targets) {
    const entry = paths.get(file.depotPath);
    if (entry === undefined) {
      paths.set(file.depotPath, { file, selected: new Set([cl]) });
    } else {
      entry.selected.add(cl);
    }
  }
  const headBlobs = lookupBlobsAtBatch("HEAD", [...paths.values()].map(({ file }) => depotToRepoRel(file.depotPath)), ctx.repoRoot);
  const knownBlobs = new Set([...headBlobs.values()].filter((blob): blob is string => blob !== null));
  const restorePlan = prepareRestoreBlobPlan(targets, state, ctx.repoRoot, knownBlobs);
  const prepared: OwnershipTransitionPreparation["files"] = [];
  for (const [depotPath, { file, selected }] of paths) {
    const rel = depotToRepoRel(depotPath);
    ctx.globals.undoWorktreeRecorder?.record(rel);
    const beforeOwners = Object.entries(state.changelists)
      .filter(([, changelist]) => changelist.files.some((entry) => entry.depotPath === depotPath)).map(([cl]) => cl);
    const beforeCheckpoint = state.ownership?.[depotPath] ?? null;
    if (beforeCheckpoint !== null) {
      const snapshot = readTextOwnershipSnapshot(ctx, depotPath);
      if (snapshot.input.pendingRevision !== sourcePending || snapshot.input.baseIdentity.commit !== head.sha) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Ownership source changed for ${rel}.` });
      }
      const resolution = resolveCheckpointOwnership(snapshot.input);
      if (source !== undefined && createHash("sha256").update(resolution.work).digest("hex") !== source.workDigests.get(file.workspacePath)) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Shelf working image changed: ${rel}.` });
      }
      const allOwners = checkpointChangelists(beforeCheckpoint);
      if (selected.size > 1 && [...allOwners].every((owner) => selected.has(owner))) {
        if (resolution.status !== "resolved") {
          throw new SodaError({ code: "OWNERSHIP_UNRESOLVED", sdMessage: `Ownership is unresolved for ${rel}.` });
        }
        prepared.push({
          path: rel, depotPath, beforeCheckpoint, afterCheckpoint: null, beforeOwners, afterOwners: [],
          workBefore: resolution.work, write: { before: resolution.work, after: resolution.base },
        });
        continue;
      }
      if (selected.size !== 1) {
        throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: `Conflicting revert selection for ${rel}.` });
      }
      const cl = [...selected][0];
      let consumption = prepareOwnershipConsumption(resolution, cl, "revert");
      if (consumption.originalEvidence !== undefined) {
        const archive = await writeOwnershipEvidence(ctx, { [depotPath]: consumption.originalEvidence });
        consumption = prepareOwnershipConsumption(resolution, cl, "revert", resolution.baseIdentity, archive);
      }
      prepared.push({
        path: rel, depotPath, beforeCheckpoint, afterCheckpoint: consumption.afterCheckpoint,
        beforeOwners, afterOwners: consumption.afterCheckpoint === null ? [] : [...checkpointChangelists(consumption.afterCheckpoint)],
        workBefore: resolution.work, write: { before: resolution.work, after: consumption.work },
      });
      continue;
    }
    const before = fs.existsSync(file.workspacePath) ? fs.readFileSync(file.workspacePath) : null;
    if (source !== undefined && (before === null ? null : createHash("sha256").update(before).digest("hex")) !== source.workDigests.get(file.workspacePath)) {
      throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Shelf working image changed: ${rel}.` });
    }
    let after: Buffer | null;
    if (file.action === "add") {
      after = null;
    } else if (file.action === "edit" || file.action === "delete") {
      const plan = restorePlan.get(restoreTargetKey([...selected][0], file));
      if (plan?.blobSha === undefined || plan.error !== undefined) {
        throw new SodaError({ sdMessage: `Cannot prepare restore for ${rel}: ${plan?.error ?? "no recorded have-revision"}.` });
      }
      after = await worktreeFormAsyncValidatedBlob(ctx.repoRoot, rel, plan.blobSha);
    } else {
      throw new SodaError({ sdMessage: `Cannot revert unsupported ${file.action} action for ${rel}.` });
    }
    prepared.push({
      path: rel, depotPath, beforeCheckpoint: null, afterCheckpoint: null, beforeOwners, afterOwners: [],
      workBefore: before, write: { before, after },
    });
  }
  const operationId = randomUUID();
  await stageOwnershipOperation(ctx, {
    operationId, command: "revert", args, sourcePending, stagedPending: ownershipPendingRevision(state),
    head: { sha: head.sha, ref: head.ref }, refs: [], files: prepared,
  });
  await resumeOwnershipOperation(ctx, { operationId, command: "revert", args });
}

function recordRevertPerfResult(perfStats: RevertPerfStats | undefined, result: ResultSet | StructuredResult): void {
  if (!perfStats || !(result instanceof ResultSet) || perfStats.attemptedPaths > 0) {
    return;
  }
  for (const record of result.records) {
    let hasPath = false;
    for (const field of record.fields) {
      if (field.tag === "path") {
        hasPath = true;
      } else if (field.tag === "action" && field.value === "reverted") {
        perfStats.reverted += 1;
      } else if (field.tag === "warning") {
        perfStats.warnings += 1;
      } else if (field.tag === "error") {
        perfStats.errors += 1;
      }
    }
    if (hasPath) {
      perfStats.attemptedPaths += 1;
    }
  }
}

interface RestoreOutcome {
  removeFromPending: boolean;
  warning?: string;
  error?: string;
  staleHead?: boolean;
}

interface RestoreBlobPlan {
  repoRel: string;
  blobSha?: string;
  error?: string;
}

function restoreTargetKey(cl: string, file: OpenedFile): string {
  return `${cl}::${normalizePath(file.workspacePath)}`;
}

function shouldPrepareRestoreBlob(file: OpenedFile, state: PendingState): boolean {
  if ((file.action !== "edit" && file.action !== "delete") || !file.haveRev || file.haveRev === "0") {
    return false;
  }
  return state.ownership?.[file.depotPath] === undefined;
}

function validationError(repoRel: string, blobSha: string, validation: BlobObjectValidation): string | undefined {
  switch (validation.status) {
    case "blob":
      return undefined;
    case "invalid-id":
      return `refusing to materialize ${repoRel} from ${blobSha}: not a blob id`;
    case "non-blob":
      return `refusing to materialize ${repoRel} from ${blobSha}: object type is ${validation.type}, not blob`;
    case "missing":
    case "unreadable":
      return `refusing to materialize ${repoRel} from ${blobSha}: not a readable git object`;
  }
}

function prepareRestoreBlobPlan(
  targets: { cl: string; file: OpenedFile }[],
  state: PendingState,
  repoRoot: string,
  knownBlobIds: Set<string>,
): Map<string, RestoreBlobPlan> {
  const plan = new Map<string, RestoreBlobPlan>();
  const blobShas: string[] = [];

  for (const target of targets) {
    if (!shouldPrepareRestoreBlob(target.file, state)) {
      continue;
    }
    const repoRel = path.relative(repoRoot, target.file.workspacePath).split(path.sep).join("/");
    const key = restoreTargetKey(target.cl, target.file);
    try {
      const blobSha = resolveHaveBlob(target.file.haveRev!, repoRel, repoRoot);
      plan.set(key, { repoRel, blobSha });
      blobShas.push(blobSha);
    } catch (err) {
      plan.set(key, {
        repoRel,
        error: (err instanceof Error ? err : new Error(String(err))).message,
      });
    }
  }

  // The batched HEAD lookup already proved every returned oid is a blob. Do
  // not ask cat-file to validate those same oids a second time.
  const validations = validateBlobObjectsBatch(
    blobShas.filter((blobSha) => !knownBlobIds.has(blobSha)),
    repoRoot,
  );
  for (const [key, entry] of plan) {
    if (!entry.blobSha) {
      continue;
    }
    const validation = knownBlobIds.has(entry.blobSha)
      ? { status: "blob" as const }
      : validations.get(entry.blobSha) ?? { status: "unreadable" as const };
    const error = validationError(entry.repoRel, entry.blobSha, validation);
    if (error) {
      plan.set(key, { repoRel: entry.repoRel, error });
    }
  }
  return plan;
}

/**
 * Find an opened file. When a changelist filter is given, prefer the entry in
 * that changelist (a chunk-split file is opened in several CLs at once), so
 * `revert -c <cl>` targets the right one instead of the first match.
 */
function findOpenedInCl(state: PendingState, abs: string, filterCl: string | undefined): { cl: string; file: OpenedFile } | null {
  if (filterCl) {
    const key = normalizePath(abs);
    const file = state.changelists[filterCl]?.files.find((f) => normalizePath(f.workspacePath) === key);
    if (file) {
      return { cl: filterCl, file };
    }
  }
  return findOpenedFile(state, abs);
}

/**
 * Confirm a restored file still matches HEAD, reporting stale HEAD when it does
 * not. Returns null when there is nothing to report.
 *
 * `restoredBytes` is what was just written, materialized from `haveSha`. When
 * HEAD holds that same blob for this path, the checkout form git would produce
 * for HEAD is by definition those same bytes, so the comparison needs no git at
 * all. Re-deriving it costs three spawns per file (read the HEAD blob, hash it
 * back, smudge it), which is why sha equality is settled first.
 *
 * `headSha` is the caller's batched lookup: a sha to compare, null when the
 * path is absent from HEAD, or undefined when it was not resolved and this must
 * fall back to reading HEAD directly.
 */
async function confirmRestoredAgainstHead(
  repoRoot: string,
  rel: string,
  workspacePath: string,
  haveSha: string,
  restoredBytes: Buffer,
  headSha: string | null | undefined,
): Promise<RestoreOutcome | null> {
  if (headSha === null) {
    return null;
  }
  try {
    let expected: Buffer;
    if (headSha !== undefined && headSha === haveSha) {
      expected = restoredBytes;
    } else {
      const headBytes = await readHeadBlobAsync(repoRoot, rel);
      if (headBytes === null) {
        return null;
      }
      expected = await worktreeFormAsync(repoRoot, rel, { bytes: headBytes });
    }
    const restored = fs.readFileSync(workspacePath);
    if (!expected.equals(restored)) {
      return { removeFromPending: true, staleHead: true };
    }
  } catch (err) {
    return {
      removeFromPending: true,
      warning: `could not confirm restored content against HEAD: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
    };
  }
  return null;
}

async function applyRestore(
  file: OpenedFile,
  repoRoot: string,
  headShaByRel?: Map<string, string | null>,
  restorePlan?: RestoreBlobPlan,
): Promise<RestoreOutcome> {
  switch (file.action) {
    case "edit": {
      if (!file.haveRev || file.haveRev === "0") {
        const rel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
        const headBlob = await readHeadBlobAsync(repoRoot, rel);
        if (headBlob === null) {
          // Impossible pair from older shelf-restore: edit with no HEAD baseline.
          // Current HEAD has no file, so restore is add-semantics (unlink).
          try {
            if (fs.existsSync(file.workspacePath)) {
              fs.unlinkSync(file.workspacePath);
            }
            return { removeFromPending: true };
          } catch (err) {
            return {
              removeFromPending: true,
              warning: `un-opened but could not remove workspace file: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
            };
          }
        }
        // Compare against HEAD in the checkout form the working tree actually
        // holds, or eol and smudge filters read as a content mismatch. Both
        // reads use the uncapped async twins so a blob past the synchronous git
        // buffer limit still restores.
        const headBytes = await worktreeFormAsync(repoRoot, rel, { bytes: headBlob });
        let workBytes: Buffer;
        try {
          workBytes = fs.readFileSync(file.workspacePath);
        } catch (err) {
          return {
            removeFromPending: false,
            error: `cannot read workspace file: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
          };
        }
        if (headBytes.equals(workBytes)) {
          return { removeFromPending: true };
        }
        return {
          removeFromPending: false,
          error: `cannot restore (no recorded have-revision for ${file.action})`,
        };
      }
      const editRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
      let editBytes: Buffer;
      let editHaveSha: string;
      if (!restorePlan || restorePlan.error || !restorePlan.blobSha) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${restorePlan?.error ?? "restore blob was not prevalidated"}`,
        };
      }
      try {
        editHaveSha = restorePlan.blobSha;
        editBytes = await worktreeFormAsyncValidatedBlob(repoRoot, editRel, editHaveSha);
      } catch (err) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        };
      }
      try {
        writeWorktreeBytes(repoRoot, editRel, editBytes);
      } catch (err) {
        return {
          removeFromPending: false,
          warning: `left open because the workspace could not be updated: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        };
      }
      // Compare against HEAD in the same checkout (filter-applied) form we just
      // wrote, so a byte-clean restore is not misread as stale HEAD on
      // autocrlf/smudge repos.
      const editOutcome = await confirmRestoredAgainstHead(
        repoRoot,
        editRel,
        file.workspacePath,
        editHaveSha,
        editBytes,
        headShaByRel?.get(editRel),
      );
      if (editOutcome) {
        return editOutcome;
      }
      return { removeFromPending: true };
    }
    case "delete": {
      if (!file.haveRev || file.haveRev === "0") {
        return {
          removeFromPending: false,
          error: `cannot restore (no recorded have-revision for ${file.action})`,
        };
      }
      const deleteRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
      let deleteBytes: Buffer;
      let deleteHaveSha: string;
      if (!restorePlan || restorePlan.error || !restorePlan.blobSha) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${restorePlan?.error ?? "restore blob was not prevalidated"}`,
        };
      }
      try {
        deleteHaveSha = restorePlan.blobSha;
        deleteBytes = await worktreeFormAsyncValidatedBlob(repoRoot, deleteRel, deleteHaveSha);
      } catch (err) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        };
      }
      try {
        writeWorktreeBytes(repoRoot, deleteRel, deleteBytes);
      } catch (err) {
        return {
          removeFromPending: false,
          warning: `left open because the workspace could not be updated: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        };
      }
      const deleteOutcome = await confirmRestoredAgainstHead(
        repoRoot,
        deleteRel,
        file.workspacePath,
        deleteHaveSha,
        deleteBytes,
        headShaByRel?.get(deleteRel),
      );
      if (deleteOutcome) {
        return deleteOutcome;
      }
      return { removeFromPending: true };
    }
    case "add": {
      try {
        if (fs.existsSync(file.workspacePath)) {
          fs.unlinkSync(file.workspacePath);
        }
        return { removeFromPending: true };
      } catch (err) {
        return {
          removeFromPending: true,
          warning: `un-opened but could not remove workspace file: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        };
      }
    }
    case "branch":
    case "integrate":
      return {
        removeFromPending: false,
        error: `revert for action '${file.action}' is not yet implemented`,
      };
    default:
      return {
        removeFromPending: false,
        error: `unknown action '${file.action}'`,
      };
  }
}
