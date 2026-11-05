import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { pal } from "../git/pal.js";
import { mainGitDir } from "../git/head.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";
import { listShelfEntries } from "../workspace/shelves-list.js";
import { carryJournalExists } from "../workspace/carryJournal.js";
import { statePath, worktreesRoot } from "../workspace/paths.js";
import {
  readUnsubmitTransaction,
  unsubmitBase,
  unsubmitChangelist,
  unsubmitMode,
  unsubmitRemovedCommitCount,
} from "../workspace/unsubmitTransaction.js";
import { tryRepoIdentity, sameRepoIdentity, type RepoIdentity } from "../workspace/repoIdentity.js";
import { readRecords } from "../journal/log.js";
import { journalDir } from "../journal/paths.js";
import type { JournalBeginRecord, JournalEndRecord } from "../journal/types.js";
import { isRuntimeString } from "../domain/runtime-type.js";
import { readOwnershipOperation } from "../chunks/operation.js";

export interface RecoveryScanContext {
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
  homeDir: string;
  staleCheckoutRefresh?: { refreshed: false } | { refreshed: true; from: string; to: string };
}

export interface RecoverySidequest {
  kind: "sidequest";
  name: string;
  state: string;
  path: string;
  stream: string;
  streamTip: string | null;
  worktreeExists: boolean;
  issue: "missing-stream-ref" | "missing-worktree" | null;
  mergedCommit?: string;
}

export interface RecoveryStaleCheckoutMarker {
  kind: "stale-checkout-marker";
  worktree: string;
  from: string;
  to: string;
  action: string;
}

export interface RecoveryArtifacts {
  sidequests: RecoverySidequest[];
  shelves: Array<{ kind: "shelf"; id: string; sourceCl: string }>;
  carryJournals: Array<{ kind: "carry-journal"; worktree: string }>;
  staleCheckouts: RecoveryStaleCheckoutMarker[];
  lockCompromises: RecoveryLockCompromise[];
  unsubmits: RecoveryUnsubmit[];
  ownershipOperations: RecoveryOwnershipOperation[];
  count: number;
}

export interface RecoveryOwnershipOperation {
  kind: "ownership-operation";
  operationId: string;
  worktree: string;
  command: string;
  args: string[];
  resumeCommand: string;
  adoptCommand: string;
  inspectionCommand: "sd recovery scan";
}

export interface RecoveryUnsubmit {
  kind: "unsubmit";
  operationId: string;
  worktree: string;
  phase: string;
  oldTip: string;
  parent: string;
  targetRef: string;
  recoveryRef: string;
  changelist: string | null;
  mode?: "single" | "range";
  base?: string;
  removedCommits?: number;
  recoveryCommand: "sd unsubmit";
  inspectionCommand: "sd recovery scan";
}

export interface RecoveryLockCompromise {
  kind: "journal-lock-compromise";
  eventId: string;
  command: string;
  worktree: string | null;
  stream?: string;
  head?: string;
  message: string;
  errorName: string;
  errorCode: string;
  action: string;
}

export function scanRecoveryArtifacts(ctx: RecoveryScanContext): RecoveryArtifacts {
  const hereIdentity = tryRepoIdentity(path.dirname(mainGitDir(ctx.repoRoot)));
  const sidequests = Object.values(readGlobalSidequests(ctx.homeDir).sidequests)
    .filter((entry) =>
      hereIdentity !== null
      && entry.repoIdentity !== undefined
      && sameRepoIdentity(/* SAFETY: asserted as RepoIdentity. */ entry.repoIdentity as RepoIdentity, hereIdentity),
    )
    .map((entry): RecoverySidequest => {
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
        mergedCommit: entry.mergedCommit,
      };
    });
  const shelves = listShelfEntries(ctx.workspaceDir).map((entry) => ({
    kind: "shelf" as const,
    id: entry.id,
    sourceCl: entry.sourceCl,
  }));
  const carryJournals = listWorktreeNames(ctx.workspaceDir)
    .filter((wtName) => carryJournalExists(ctx.workspaceDir, wtName))
    .map((wtName) => ({ kind: "carry-journal" as const, worktree: wtName }));
  const staleCheckouts = readStaleCheckoutMarkers(ctx.workspaceDir, ctx.wtName, ctx.staleCheckoutRefresh);
  const lockCompromises = readLockCompromises(ctx.workspaceDir);
  const unsubmits = listWorktreeNames(ctx.workspaceDir).flatMap((wtName): RecoveryUnsubmit[] => {
    const transaction = readUnsubmitTransaction(ctx.workspaceDir, wtName);
    if (!transaction || transaction.phase === "complete") {
      return [];
    }
    const projection: RecoveryUnsubmit = {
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
      inspectionCommand: "sd recovery scan",
    };
    if (transaction.version === 2) {
      projection.mode = unsubmitMode(transaction);
      projection.base = unsubmitBase(transaction);
      projection.removedCommits = unsubmitRemovedCommitCount(transaction);
    }
    return [projection];
  });
  const ownershipOperations = listWorktreeNames(ctx.workspaceDir).flatMap((wtName): RecoveryOwnershipOperation[] => {
    const transition = readOwnershipOperation({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, wtName });
    if (transition === null) {
      return [];
    }
    const resumeArgs = [transition.command, ...transition.args].map(recoveryCommandToken);
    return [{
      kind: "ownership-operation",
      operationId: transition.operationId,
      worktree: wtName,
      command: transition.command,
      args: [...transition.args],
      resumeCommand: `sd ${resumeArgs.join(" ")}`,
      adoptCommand: `sd recovery adopt ${recoveryCommandToken(transition.operationId)}`,
      inspectionCommand: "sd recovery scan",
    }];
  });
  return {
    sidequests,
    shelves,
    carryJournals,
    staleCheckouts,
    lockCompromises,
    unsubmits,
    ownershipOperations,
    count: sidequests.length + shelves.length + carryJournals.length + staleCheckouts.length +
      lockCompromises.length + unsubmits.length + ownershipOperations.length,
  };
}

function recoveryCommandToken(value: string): string {
  return /^[A-Za-z0-9._/-]+$/.test(value) ? value : JSON.stringify(value);
}

function readLockCompromises(workspaceDir: string): RecoveryLockCompromise[] {
  const groups = new Map<string, { begin?: JournalBeginRecord; end?: JournalEndRecord }>();
  for (const record of readRecords(journalDir(workspaceDir), 200)) {
    const group = groups.get(record.eventId) ?? {};
    if (record.type === "begin") {
      group.begin = record;
    } else if (record.type === "end") {
      group.end = record;
    }
    groups.set(record.eventId, group);
  }
  return Array.from(groups.values()).flatMap((group): RecoveryLockCompromise[] => {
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
      action: `inspect with sd journal ${end.eventId}; do not delete .lock while another sd process may be active`,
    }];
  });
}

function listWorktreeNames(workspaceDir: string): string[] {
  const root = worktreesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
}

function readStaleCheckoutMarkers(workspaceDir: string, wtName: string, staleCheckoutRefresh?: { refreshed: false } | { refreshed: true; from: string; to: string }): RecoveryStaleCheckoutMarker[] {
  if (staleCheckoutRefresh?.refreshed) {
    return [{
      kind: "stale-checkout-marker",
      worktree: wtName,
      from: staleCheckoutRefresh.from,
      to: staleCheckoutRefresh.to,
      action: "run sd recovery fix",
    }];
  }
  return listWorktreeNames(workspaceDir)
    .map((entryWtName) => {
      const stateFile = statePath(workspaceDir, entryWtName);
      if (!fs.existsSync(stateFile)) {
        return null;
      }
      const state = /* SAFETY: asserted as { staleCheckout?: { from?: unknown; to?: unknown } }. */ JSON.parse(fs.readFileSync(stateFile, "utf8")) as { staleCheckout?: { from?: unknown; to?: unknown } };
      const staleCheckout = state.staleCheckout;
      if (!staleCheckout || !isRuntimeString(staleCheckout.from) || !isRuntimeString(staleCheckout.to)) {
        return null;
      }
      return {
        kind: "stale-checkout-marker" as const,
        worktree: entryWtName,
        from: staleCheckout.from,
        to: staleCheckout.to,
        action: "run sd recovery fix",
      };
    })
    .filter((entry): entry is RecoveryStaleCheckoutMarker => entry !== null);
}
