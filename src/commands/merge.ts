import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { revParse, isAncestor } from "../git/plumbing.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { withCarryGuard, assertNoCarryJournal } from "../workspace/carryJournal.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { recordMerge } from "./reconcileShared.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts, SideRef } from "../domain/types.js";
import type { SdContext } from "../context.js";

/**
 * sd merge <stream> — merge a local stream into the current one (gap #1). It
 * rides the shared merge recorder: a true overlap records a structured conflict
 * plus a durable MergeTransaction, the source stream is never moved, submit is
 * blocked until resolved, and finalize builds a correct 2-parent merge commit on
 * the current stream. A fast-forward or disjoint merge records cleanly and
 * finalizes with no conflicts to resolve.
 */
export function registerMerge(globals: SdGlobalOpts) {
  return async (source: string, cmdOpts: { f?: boolean }) => {
    return runCommand("merge", globals, async (ctx) =>
      withCarryGuard(ctx.workspaceDir, ctx.wtName, () => mergeStream(ctx, source, Boolean(cmdOpts.f))),
    );
  };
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
      hint: "Resolve each file ('sd resolve <file> --accept <ref>'), then 'sd submit'. 'sd conflicts' lists what remains.",
    });
  }

  const streams = readStreams(ctx.workspaceDir);
  const current = currentStream(streams, ctx.wtName);
  if (current === DEFAULT_STREAM) {
    throw new SodaError({
      sdMessage: "soda: 'sd merge <stream>' merges into a named stream; you are on the default stream.",
      hint: "Switch to a stream with 'sd stream <name>' first.",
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
