import { ResultSet } from "../domain/ResultSet.js";
import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { revParse, isAncestor } from "../git/plumbing.js";
import { writeWorktreeFiltered } from "../git/materialize.js";
import { pal } from "../git/pal.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { withCarryGuard, assertNoCarryJournal } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { mutatePending, readPending } from "../workspace/pending.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { readMergeTransaction, deleteMergeTransaction, mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { unionChangedPaths } from "../merge/mergeCommits.js";
import { applyFileMode } from "../merge/fileMode.js";
import { depotToRepoRel } from "../domain/depotPath.js";
import { recordMerge } from "./reconcileShared.js";
import { finalizeMerge } from "./submit.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts, SideRef } from "../domain/types.js";
import type { SdContext } from "../context.js";
import type { MergeTransaction } from "../domain/types.js";
import { readHeadDirect } from "../git/head.js";
import { getActivePerf } from "../platform/perf.js";
import { statusRecordsWithoutPhantoms } from "../reconcile/phantomHeal.js";

/**
 * sd merge <stream> — merge a local stream into the current one (gap #1). It
 * rides the shared merge recorder: a true overlap records a structured conflict
 * plus a durable MergeTransaction, the source stream is never moved, submit is
 * blocked until resolved, and finalize builds a correct 2-parent merge commit on
 * the current stream. A fast-forward or disjoint merge records cleanly and
 * finalizes with no conflicts to resolve.
 *
 * sd merge abort backs out of an in-flight merge, restoring the pre-merge
 * worktree and dropping the transaction. sd merge continue finalizes it,
 * identical to `sd submit`.
 */
export function registerMerge(globals: SdGlobalOpts) {
  return async (source: string | undefined, cmdOpts: { f?: boolean; abort?: boolean; continue?: boolean }) => {
    return runCommand("merge", globals, async (ctx) => {
      // The three modes are mutually exclusive: a stream to merge, abort, or
      // continue. Reject conflicting combinations rather than silently pick one.
      const modes = [source ? "merge" : null, cmdOpts.abort ? "abort" : null, cmdOpts.continue ? "continue" : null].filter(
        (m): m is string => m !== null,
      );
      if (modes.length > 1) {
        throw new SodaError({
          sdMessage: `soda: 'sd merge' takes exactly one of: <stream>, abort, continue (got ${modes.join(" + ")}).`,
        });
      }
      if (cmdOpts.abort) {
        return withCarryGuard(ctx.workspaceDir, ctx.wtName, () => abortMerge(ctx, "merge"));
      }
      if (cmdOpts.continue) {
        return continueMerge(ctx);
      }
      if (!source) {
        throw new SodaError({
          sdMessage: "soda: 'sd merge' needs a stream to merge, or abort / continue.",
          hint: "Run 'sd stream' to list streams.",
        });
      }
      return withCarryGuard(ctx.workspaceDir, ctx.wtName, () => mergeStream(ctx, source, Boolean(cmdOpts.f)));
    }, cmdOpts.continue ? { ownershipRecoveryAccess: "inspect" } : {});
  };
}

/** Restore one path's worktree content to a commit: write its bytes + mode, or
 *  remove it when the commit does not have it. */
function restorePathToCommit(repoRoot: string, commit: string, rel: string): void {
  const abs = path.join(repoRoot, rel);
  const m = pal.commit.lsTreePath(commit, rel, repoRoot).stdout.trim().match(/^(\d+) \w+ ([0-9a-f]+)\t/);
  if (!m) {
    if (fs.existsSync(abs)) {
      fs.rmSync(abs);
    }
    return;
  }
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  writeWorktreeFiltered(repoRoot, rel, { blobSha: m[2] });
  applyFileMode(abs, m[1]);
}

export async function abortMerge(ctx: SdContext, command = "merge"): Promise<ResultSet> {
  const perf = getActivePerf();
  // Take the WORKSPACE lock FIRST and re-read the transaction inside it: a
  // concurrent `sd submit` / `sd merge continue` (which do not take the carry
  // guard) could finalize and delete the transaction between a pre-lock read and
  // the lock, after which restoring to currentCommit would clobber the merge.
  const restored = await withLock(ctx.workspaceDir, async (): Promise<{ union: string[]; targetRef: string }> => {
    const t = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
    if (!t) {
      throw new SodaError({
        sdMessage: "soda: no merge in progress to abort.",
        hint: "Run 'sd merge <stream>' to start one.",
      });
    }
    perf?.startSpan("abort:preflight");
    const cleanFastPath = isCleanPreMergeState(ctx, t);
    perf?.endSpan("abort:preflight", { outcome: "success", cleanFastPath });
    if (cleanFastPath) {
      perf?.recordEvent("abort:fast-path", { reason: "clean-current-commit" });
      perf?.startSpan("abort:clear-state");
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 2, conflicts: [] });
      deleteMergeTransaction(ctx.workspaceDir, ctx.wtName);
      perf?.endSpan("abort:clear-state", { outcome: "success", pathCount: 0 });
      return { union: [], targetRef: t.targetRef };
    }
    perf?.startSpan("abort:compute-union");
    const union = unionChangedPaths(ctx.repoRoot, t.base, t.currentCommit, t.incomingCommit);
    perf?.endSpan("abort:compute-union", { outcome: "success", pathCount: union.length });
    // Restore every merge-touched path to the current tip, dropping clean writes
    // and conflict markers, then clear the records and the transaction.
    perf?.startSpan("abort:restore-paths", { pathCount: union.length });
    for (const rel of union) {
      restorePathToCommit(ctx.repoRoot, t.currentCommit, rel);
    }
    perf?.endSpan("abort:restore-paths", { outcome: "success", pathCount: union.length });
    perf?.startSpan("abort:clear-state");
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 2, conflicts: [] });
    deleteMergeTransaction(ctx.workspaceDir, ctx.wtName);
    perf?.endSpan("abort:clear-state", { outcome: "success", pathCount: union.length });
    return { union, targetRef: t.targetRef };
  });

  // The restored paths match the current tip again; drop them from pending (and
  // their chunk ownership) so the aborted merge leaves no ghost-opened files or
  // stale assignments.
  const unionSet = new Set(restored.union);
  perf?.startSpan("abort:pending-cleanup", { pathCount: unionSet.size });
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const now = new Date().toISOString();
    for (const c of Object.values(state.changelists)) {
      const before = c.files.length;
      const kept: typeof c.files = [];
      for (const f of c.files) {
        if (unionSet.has(depotToRepoRel(f.depotPath))) {
          if (state.ownership) {
            delete state.ownership[f.depotPath];
          }
        } else {
          kept.push(f);
        }
      }
      c.files = kept;
      if (c.files.length !== before) {
        c.updatedAt = now;
      }
    }
  });
  perf?.endSpan("abort:pending-cleanup", { outcome: "success", pathCount: unionSet.size });

  const rs = new ResultSet(command);
  rs.addRecord(
    [
      { tag: "status", value: "aborted" },
      { tag: "target", value: restored.targetRef },
    ],
    "Aborted the in-flight merge and restored the pre-merge state.",
  );
  return rs;
}

function isCleanPreMergeState(ctx: SdContext, transaction: MergeTransaction): boolean {
  if (readHeadDirect(ctx.repoRoot).sha !== transaction.currentCommit) {
    return false;
  }
  const status = pal.index.statusFull(ctx.repoRoot);
  if (status.status !== 0 || statusRecordsWithoutPhantoms(ctx.repoRoot, status.stdout).length > 0) {
    return false;
  }
  const indexTree = pal.index.writeTree({ cwd: ctx.repoRoot });
  const currentTree = revParse(`${transaction.currentCommit}^{tree}`, ctx.repoRoot);
  if (indexTree.status !== 0 || !currentTree || indexTree.stdout.trim() !== currentTree) {
    return false;
  }
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  if (Object.values(pending.changelists).some((changelist) => changelist.files.length > 0)) {
    return false;
  }
  return readConflicts(ctx.workspaceDir, ctx.wtName).conflicts.length === 0;
}

async function continueMerge(ctx: SdContext): Promise<ResultSet> {
  if (!mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: "soda: no merge in progress to continue.",
      hint: "Run 'sd merge <stream>' to start one.",
    });
  }
  // Call finalize DIRECTLY (not submitChangelist): finalize re-reads the
  // transaction under the lock and errors if it vanished, so a concurrent abort
  // or submit can never make --continue fall through to a normal changelist
  // submit that commits unrelated pending work.
  return finalizeMerge(ctx, undefined);
}

async function mergeStream(ctx: SdContext, source: string, force: boolean): Promise<ResultSet> {
  // An interrupted pull may have left a durable carry journal: refuse before
  // touching the worktree so the carried edit is never lost.
  assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "merging");

  // A merge already in flight must be finalized (or its records cleared) before a
  // new merge can be recorded over them.
  if (mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: "soda: a stream merge is already in progress; finalize it before starting another.",
      hint: "Resolve each file ('sd resolve <file> -a <ref>'), then 'sd submit'. 'sd conflicts' lists what remains.",
    });
  }

  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const current = currentStream(streams, ctx.wtName);
  if (current === DEFAULT_STREAM) {
    throw new SodaError({
      sdMessage: "soda: 'sd merge <stream>' merges into a named stream; you are on the default stream.",
      hint: "Switch to a stream with 'sd stream switch <name>' first.",
    });
  }
  if (source === current) {
    throw new SodaError({ sdMessage: `soda: cannot merge stream ${source} into itself.` });
  }
  if (!streams.streams[source]) {
    throw new SodaError({
      sdMessage: `soda: unknown stream ${source}.`,
      hint: "Run 'sd stream' to list streams.",
    });
  }

  const theirs = revParse(`refs/sd/streams/${source}`, ctx.repoRoot);
  if (!theirs) {
    throw new SodaError({ sdMessage: `soda: stream ${source} has no commits to merge.` });
  }
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: stream ${current} has no commits.` });
  }

  if (theirs === ours) {
    return mergeStatus(current, source, "up-to-date", `stream ${current} is already up to date with stream ${source}.`);
  }
  if (isAncestor(theirs, ours, ctx.repoRoot)) {
    return mergeStatus(current, source, "ahead", `stream ${current} already contains stream ${source}; nothing to merge.`);
  }

  // Fast-forward (current strictly behind source) or true divergence: record the
  // merge. A fast-forward / disjoint merge records cleanly; an overlap records
  // conflicts. Either way finalize builds the 2-parent commit.
  const currentRef: SideRef = {
    ref: current,
    name: `stream ${current}`,
    kind: "stream",
    location: "local",
    current: true,
    commit: ours,
  };
  const otherRef: SideRef = {
    ref: source,
    name: `stream ${source}`,
    kind: "stream",
    location: "local",
    current: false,
    commit: theirs,
  };

  const { conflicts } = await recordMerge(ctx, {
    ours,
    theirs,
    origin: "stream-merge",
    currentRef,
    otherRef,
    targetRef: `refs/sd/streams/${current}`,
    label: "merge",
    force,
  });

  const rs = new ResultSet("merge");
  const summary =
    conflicts.length > 0
      ? `merging stream ${source} into ${current}: ${conflicts.length} conflict(s) recorded. ` +
        `Resolve each file, then 'sd submit' to finalize the merge.`
      : `merging stream ${source} into ${current}: no conflicts. Run 'sd submit' to finalize the merge.`;
  rs.addRecord(
    [
      { tag: "status", value: conflicts.length > 0 ? "conflicted" : "merged" },
      { tag: "stream", value: current },
      { tag: "source", value: source },
      { tag: "current", value: ours },
      { tag: "incoming", value: theirs },
      { tag: "conflicts", value: conflicts.length },
    ],
    summary,
  );
  for (const c of conflicts) {
    rs.addRecord(
      [
        { tag: "path", value: c.path },
        { tag: "status", value: "unresolved" },
      ],
      c.path,
    );
  }
  return rs;
}

function mergeStatus(stream: string, source: string, status: string, text: string): ResultSet {
  const rs = new ResultSet("merge");
  rs.addRecord(
    [
      { tag: "status", value: status },
      { tag: "stream", value: stream },
      { tag: "source", value: source },
    ],
    text,
  );
  return rs;
}
