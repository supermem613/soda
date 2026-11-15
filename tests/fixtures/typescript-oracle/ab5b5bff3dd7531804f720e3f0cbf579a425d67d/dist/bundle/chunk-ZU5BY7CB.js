import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  recordMerge
} from "./chunk-QBFXJRAR.js";
import {
  statusRecordsWithoutPhantoms
} from "./chunk-XRVT4HUR.js";
import {
  applyFileMode
} from "./chunk-OJDWYB2N.js";
import {
  finalizeMerge
} from "./chunk-AYY57MDC.js";
import {
  deleteMergeTransaction,
  mergeTransactionExists,
  readMergeTransaction
} from "./chunk-XKYPAPXZ.js";
import {
  readConflicts,
  writeConflictsDirect
} from "./chunk-M3UCV6DB.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  assertNoCarryJournal,
  depotToRepoRel,
  runCommand,
  withCarryGuard
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  currentStream,
  dropAssignments,
  isAncestor,
  mutatePending,
  mutateStreams,
  pal,
  readPending,
  readStreams,
  revParse,
  unionChangedPaths,
  withLock,
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";
import {
  getActivePerf,
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/commands/merge.ts
import path from "node:path";
function registerMerge(globals) {
  return async (source, cmdOpts) => {
    return runCommand("merge", globals, async (ctx) => {
      const modes = [source ? "merge" : null, cmdOpts.abort ? "abort" : null, cmdOpts.continue ? "continue" : null].filter(
        (m) => m !== null
      );
      if (modes.length > 1) {
        throw new SodaError({
          sdMessage: `soda: 'sd merge' takes exactly one of: <stream>, abort, continue (got ${modes.join(" + ")}).`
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
          hint: "Run 'sd stream' to list streams."
        });
      }
      return withCarryGuard(ctx.workspaceDir, ctx.wtName, () => mergeStream(ctx, source, Boolean(cmdOpts.f)));
    });
  };
}
function restorePathToCommit(repoRoot, commit, rel) {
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
async function abortMerge(ctx, command = "merge") {
  const perf = getActivePerf();
  const restored = await withLock(ctx.workspaceDir, async () => {
    const t = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
    if (!t) {
      throw new SodaError({
        sdMessage: "soda: no merge in progress to abort.",
        hint: "Run 'sd merge <stream>' to start one."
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
  const unionSet = new Set(restored.union);
  perf?.startSpan("abort:pending-cleanup", { pathCount: unionSet.size });
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const now = (/* @__PURE__ */ new Date()).toISOString();
    for (const [clName, c] of Object.entries(state.changelists)) {
      const before = c.files.length;
      const kept = [];
      for (const f of c.files) {
        if (unionSet.has(depotToRepoRel(f.depotPath))) {
          dropAssignments(state.chunkOwnership, f.depotPath, clName);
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
      { tag: "target", value: restored.targetRef }
    ],
    "Aborted the in-flight merge and restored the pre-merge state."
  );
  return rs;
}
function isCleanPreMergeState(ctx, transaction) {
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
async function continueMerge(ctx) {
  if (!mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: "soda: no merge in progress to continue.",
      hint: "Run 'sd merge <stream>' to start one."
    });
  }
  return finalizeMerge(ctx, {});
}
async function mergeStream(ctx, source, force) {
  assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "merging");
  if (mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: "soda: a stream merge is already in progress; finalize it before starting another.",
      hint: "Resolve each file ('sd resolve <file> -a <ref>'), then 'sd submit'. 'sd conflicts' lists what remains."
    });
  }
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === void 0) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === void 0) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const current = currentStream(streams, ctx.wtName);
  if (current === DEFAULT_STREAM) {
    throw new SodaError({
      sdMessage: "soda: 'sd merge <stream>' merges into a named stream; you are on the default stream.",
      hint: "Switch to a stream with 'sd stream switch <name>' first."
    });
  }
  if (source === current) {
    throw new SodaError({ sdMessage: `soda: cannot merge stream ${source} into itself.` });
  }
  if (!streams.streams[source]) {
    throw new SodaError({
      sdMessage: `soda: unknown stream ${source}.`,
      hint: "Run 'sd stream' to list streams."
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
  const currentRef = {
    ref: current,
    name: `stream ${current}`,
    kind: "stream",
    location: "local",
    current: true,
    commit: ours
  };
  const otherRef = {
    ref: source,
    name: `stream ${source}`,
    kind: "stream",
    location: "local",
    current: false,
    commit: theirs
  };
  const { conflicts } = await recordMerge(ctx, {
    ours,
    theirs,
    origin: "stream-merge",
    currentRef,
    otherRef,
    targetRef: `refs/sd/streams/${current}`,
    label: "merge",
    force
  });
  const rs = new ResultSet("merge");
  const summary = conflicts.length > 0 ? `merging stream ${source} into ${current}: ${conflicts.length} conflict(s) recorded. Resolve each file, then 'sd submit' to finalize the merge.` : `merging stream ${source} into ${current}: no conflicts. Run 'sd submit' to finalize the merge.`;
  rs.addRecord(
    [
      { tag: "status", value: conflicts.length > 0 ? "conflicted" : "merged" },
      { tag: "stream", value: current },
      { tag: "source", value: source },
      { tag: "current", value: ours },
      { tag: "incoming", value: theirs },
      { tag: "conflicts", value: conflicts.length }
    ],
    summary
  );
  for (const c of conflicts) {
    rs.addRecord(
      [
        { tag: "path", value: c.path },
        { tag: "status", value: "unresolved" }
      ],
      c.path
    );
  }
  return rs;
}
function mergeStatus(stream, source, status, text) {
  const rs = new ResultSet("merge");
  rs.addRecord(
    [
      { tag: "status", value: status },
      { tag: "stream", value: stream },
      { tag: "source", value: source }
    ],
    text
  );
  return rs;
}

export {
  registerMerge,
  abortMerge
};
