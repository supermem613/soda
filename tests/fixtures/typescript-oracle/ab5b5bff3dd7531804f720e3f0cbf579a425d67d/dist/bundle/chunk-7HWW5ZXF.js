import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  listShelfEntries
} from "./chunk-SKXBSMAV.js";
import {
  sameRepoIdentity,
  tryRepoIdentity
} from "./chunk-FUS2ZEMR.js";
import {
  carryJournalExists,
  readRecords,
  readUnsubmitTransaction,
  unsubmitBase,
  unsubmitChangelist,
  unsubmitMode,
  unsubmitRemovedCommitCount
} from "./chunk-IPXSZ7BA.js";
import {
  journalDir,
  pal,
  readGlobalSidequests
} from "./chunk-EV4QPXXP.js";
import {
  mainGitDir,
  statePath,
  worktreesRoot
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/commands/recoveryScan.ts
import path from "node:path";
function scanRecoveryArtifacts(ctx) {
  const hereIdentity = tryRepoIdentity(path.dirname(mainGitDir(ctx.repoRoot)));
  const sidequests = Object.values(readGlobalSidequests(ctx.homeDir).sidequests).filter(
    (entry) => hereIdentity !== null && entry.repoIdentity !== void 0 && sameRepoIdentity(
      /* SAFETY: asserted as RepoIdentity. */
      entry.repoIdentity,
      hereIdentity
    )
  ).map((entry) => {
    const streamTip = pal.history.revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
    return {
      kind: "sidequest",
      name: entry.name,
      state: entry.state,
      path: entry.path,
      stream: entry.stream,
      streamTip,
      worktreeExists: fs.existsSync(entry.path),
      issue: streamTip === null ? "missing-stream-ref" : fs.existsSync(entry.path) ? null : "missing-worktree",
      mergedCommit: entry.mergedCommit
    };
  });
  const shelves = listShelfEntries(ctx.workspaceDir).map((entry) => ({
    kind: "shelf",
    id: entry.id,
    sourceCl: entry.sourceCl
  }));
  const carryJournals = listWorktreeNames(ctx.workspaceDir).filter((wtName) => carryJournalExists(ctx.workspaceDir, wtName)).map((wtName) => ({ kind: "carry-journal", worktree: wtName }));
  const staleCheckouts = readStaleCheckoutMarkers(ctx.workspaceDir, ctx.wtName, ctx.staleCheckoutRefresh);
  const lockCompromises = readLockCompromises(ctx.workspaceDir);
  const unsubmits = listWorktreeNames(ctx.workspaceDir).flatMap((wtName) => {
    const transaction = readUnsubmitTransaction(ctx.workspaceDir, wtName);
    if (!transaction || transaction.phase === "complete") {
      return [];
    }
    const projection = {
      kind: "unsubmit",
      operationId: transaction.operationId,
      worktree: wtName,
      phase: transaction.phase,
      oldTip: transaction.oldTip,
      parent: unsubmitBase(transaction),
      targetRef: transaction.targetRef,
      recoveryRef: transaction.recoveryRef,
      changelist: unsubmitChangelist(transaction),
      recoveryCommand: "sd unsubmit",
      inspectionCommand: "sd recovery scan"
    };
    if (transaction.version === 2) {
      projection.mode = unsubmitMode(transaction);
      projection.base = unsubmitBase(transaction);
      projection.removedCommits = unsubmitRemovedCommitCount(transaction);
    }
    return [projection];
  });
  return {
    sidequests,
    shelves,
    carryJournals,
    staleCheckouts,
    lockCompromises,
    unsubmits,
    count: sidequests.length + shelves.length + carryJournals.length + staleCheckouts.length + lockCompromises.length + unsubmits.length
  };
}
function readLockCompromises(workspaceDir) {
  const groups = /* @__PURE__ */ new Map();
  for (const record of readRecords(journalDir(workspaceDir), 200)) {
    const group = groups.get(record.eventId) ?? {};
    if (record.type === "begin") {
      group.begin = record;
    } else if (record.type === "end") {
      group.end = record;
    }
    groups.set(record.eventId, group);
  }
  return Array.from(groups.values()).flatMap((group) => {
    const { begin, end } = group;
    if (!end || end.status !== "error" || end.error?.code !== "ECOMPROMISED") {
      return [];
    }
    const recovery = end.recovery ?? begin?.recovery;
    return [{
      kind: "journal-lock-compromise",
      eventId: end.eventId,
      command: begin?.command ?? "",
      worktree: begin?.worktree ?? null,
      stream: recovery?.stream,
      head: recovery?.head,
      message: end.errorMessage ?? "Unable to update lock within the stale threshold",
      errorName: end.error.name,
      errorCode: end.error.code,
      action: `inspect with sd journal ${end.eventId}; do not delete .lock while another sd process may be active`
    }];
  });
}
function listWorktreeNames(workspaceDir) {
  const root = worktreesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
}
function readStaleCheckoutMarkers(workspaceDir, wtName, staleCheckoutRefresh) {
  if (staleCheckoutRefresh?.refreshed) {
    return [{
      kind: "stale-checkout-marker",
      worktree: wtName,
      from: staleCheckoutRefresh.from,
      to: staleCheckoutRefresh.to,
      action: "run sd recovery fix"
    }];
  }
  return listWorktreeNames(workspaceDir).map((entryWtName) => {
    const stateFile = statePath(workspaceDir, entryWtName);
    if (!fs.existsSync(stateFile)) {
      return null;
    }
    const state = (
      /* SAFETY: asserted as { staleCheckout?: { from?: unknown; to?: unknown } }. */
      JSON.parse(fs.readFileSync(stateFile, "utf8"))
    );
    const staleCheckout = state.staleCheckout;
    if (!staleCheckout || !isRuntimeString(staleCheckout.from) || !isRuntimeString(staleCheckout.to)) {
      return null;
    }
    return {
      kind: "stale-checkout-marker",
      worktree: entryWtName,
      from: staleCheckout.from,
      to: staleCheckout.to,
      action: "run sd recovery fix"
    };
  }).filter((entry) => entry !== null);
}

export {
  scanRecoveryArtifacts
};
