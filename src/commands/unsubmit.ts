import crypto from "node:crypto";
import path from "node:path";

import { StructuredResult } from "../domain/StructuredResult.js";
import type { OpenAction, SdGlobalOpts, Stream } from "../domain/types.js";
import { resolveFileType } from "../domain/fileType.js";
import { SodaError } from "../errors.js";
import { fetchUpstream } from "../git/divergence.js";
import { readHeadDirect } from "../git/head.js";
import { lookupBlobAt, resolveCommit } from "../git/plumbing.js";
import { pal } from "../git/pal.js";
import { fs } from "../platform/hostFs.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { nextCl } from "../workspace/counter.js";
import { ensureChangelist, mutatePending, mutateState, readPending } from "../workspace/pending.js";
import { currentStream, mutateStreams, readStreams, recordTipHistory } from "../workspace/streams.js";
import {
  readUnsubmitTransaction,
  unsubmitBase,
  unsubmitChangelist,
  unsubmitPhaseAtLeast,
  writeUnsubmitTransaction,
  type UnsubmitExpectedPath,
  type UnsubmitPhase,
  type UnsubmitTransaction,
} from "../workspace/unsubmitTransaction.js";
import { awaitBarrier } from "../workspace/testBarrier.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { hasConfiguredOrigin, type SdContext } from "../context.js";
import { depotToRepoRel, runDiagnosticCommand, toDepotPath } from "../runtime.js";
import { readEffectiveGitConfig } from "../git/configCache.js";
import { statusRecordsWithoutPhantoms } from "../reconcile/phantomHeal.js";

export interface UnsubmitResult {
  operationId: string;
  oldTip: string;
  newTip: string;
  parent: string;
  changelist: string | null;
  recoveryRef: string;
  reopened: {
    add: number;
    edit: number;
    delete: number;
    total: number;
  };
}

export function registerUnsubmit(globals: SdGlobalOpts) {
  return async () =>
    runDiagnosticCommand("unsubmit", globals, (ctx) =>
      guardedMutation(ctx.workspaceDir, ctx.wtName, "unsubmitting", () => unsubmitCurrentHead(ctx)),
    { unsubmitRecoveryAccess: "current-worktree" }, "command");
}

export async function unsubmitCurrentHead(ctx: SdContext): Promise<StructuredResult<UnsubmitResult>> {
  const existing = readUnsubmitTransaction(ctx.workspaceDir, ctx.wtName);
  if (existing && (existing.phase !== "complete" || transactionMatchesAppliedState(ctx, existing))) {
    return new StructuredResult("unsubmit", await applyTransaction(ctx, existing));
  }

  assertCleanStart(ctx);
  if (mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: "soda: a merge transaction is in progress; unsubmit is blocked.",
      hint: "Finish or abort the merge transaction before running 'sd unsubmit'.",
    });
  }

  const head = readHeadDirect(ctx.repoRoot);
  if (!head.sha) {
    throw new SodaError({ sdMessage: "soda: cannot unsubmit an unborn HEAD." });
  }

  const streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  const stream = currentStream(streams, ctx.wtName);
  const onNamedStream = stream !== DEFAULT_STREAM;
  const binding = streams.streams[stream];
  if (onNamedStream && head.ref) {
    throw new SodaError({
      sdMessage: `soda: named stream ${stream} is not on detached HEAD; unsubmit cannot prove its target ref.`,
      hint: `Run 'sd stream switch ${stream}' to restore the stream checkout, then retry.`,
    });
  }
  if (!onNamedStream && !head.ref) {
    throw new SodaError({
      sdMessage: "soda: cannot unsubmit detached HEAD outside a named Soda stream.",
      hint: "Check out a branch or switch to a named stream first.",
    });
  }
  const targetRef = onNamedStream ? `refs/sd/streams/${stream}` : head.ref!;
  const targetTip = pal.history.revParse(targetRef, ctx.repoRoot);
  if (targetTip !== head.sha) {
    throw new SodaError({
      sdMessage: `soda: cannot unsubmit because ${targetRef} is ${targetTip ?? "missing"}, but HEAD is ${head.sha}.`,
      hint: "Restore the active branch or stream identity before retrying.",
    });
  }
  if (onNamedStream && binding?.tip !== head.sha) {
    throw new SodaError({
      sdMessage: `soda: cannot unsubmit because stream ${stream} metadata is ${binding?.tip ?? "missing"}, but HEAD is ${head.sha}.`,
      hint: `Run 'sd stream switch ${stream}' to restore the stream checkout, then retry.`,
    });
  }

  const parent = soleParent(head.sha, ctx.repoRoot);
  assertUnpublished(ctx, head.sha, binding, head.ref);

  const expected = deriveExpectedPaths(ctx, parent, head.sha);
  const changelist = await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix);
  const operationId = crypto.randomUUID();
  const recoveryRef = `refs/sd/recovery/unsubmit/${operationId}`;
  const createdAt = new Date().toISOString();

  const recovery = pal.refs.updateRef(recoveryRef, head.sha, ctx.repoRoot);
  if (recovery.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: failed to create unsubmit recovery ref: ${recovery.stderr.trim()}`,
    });
  }

  const transaction: UnsubmitTransaction = {
    version: 1,
    operationId,
    targetRef,
    stream: onNamedStream ? stream : null,
    oldTip: head.sha,
    parent,
    expected,
    changelist,
    recoveryRef,
    phase: "prepared",
    createdAt,
    updatedAt: createdAt,
  };
  writeUnsubmitTransaction(ctx.workspaceDir, ctx.wtName, transaction);
  await awaitBarrier(ctx.workspaceDir, "unsubmit-after-prepared");
  return new StructuredResult("unsubmit", await applyTransaction(ctx, transaction));
}

function assertCleanStart(ctx: SdContext): void {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const opened = Object.values(pending.changelists).reduce((total, changelist) => total + changelist.files.length, 0);
  if (opened > 0) {
    throw new SodaError({
      sdMessage: `soda: ${opened} opened file(s) block unsubmit.`,
      hint: "Submit, revert, or shelf all pending changelists first.",
    });
  }

  const status = pal.index.statusFull(ctx.repoRoot);
  if (status.status !== 0) {
    throw new SodaError({ sdMessage: `soda: cannot inspect the worktree before unsubmit: ${status.stderr.trim()}` });
  }
  const entries = statusRecordsWithoutPhantoms(ctx.repoRoot, status.stdout);
  const hasUntracked = entries.some((entry) => entry.slice(0, 2) === "??");
  const hasStaged = entries.some((entry) => {
    const xy = entry.slice(0, 2);
    return xy !== "??" && xy[0] !== " ";
  });
  const hasUnstaged = entries.some((entry) => {
    const xy = entry.slice(0, 2);
    return xy !== "??" && xy[1] !== " ";
  });
  if (hasStaged) {
    throw new SodaError({
      sdMessage: "soda: staged index changes block unsubmit.",
      hint: "Restore the index to HEAD before running 'sd unsubmit'.",
    });
  }
  if (hasUnstaged) {
    throw new SodaError({
      sdMessage: "soda: unstaged worktree changes block unsubmit.",
      hint: "Submit, revert, or shelf the changes first.",
    });
  }
  if (hasUntracked) {
    throw new SodaError({
      sdMessage: "soda: untracked files block unsubmit.",
      hint: "Move, clean, or commit the untracked files first.",
    });
  }
}

function soleParent(oldTip: string, repoRoot: string): string {
  const result = pal.commit.revListParents(oldTip, repoRoot);
  if (result.status !== 0) {
    throw new SodaError({ sdMessage: `soda: cannot inspect parents for ${oldTip}: ${result.stderr.trim()}` });
  }
  const parents = result.stdout.trim().split(/\s+/).slice(1).filter(Boolean);
  if (parents.length === 0) {
    throw new SodaError({ sdMessage: `soda: cannot unsubmit root commit ${oldTip}; root support is deferred.` });
  }
  if (parents.length !== 1) {
    throw new SodaError({
      sdMessage: `soda: cannot unsubmit merge commit ${oldTip}; it has ${parents.length} parents.`,
      hint: "Merge first-parent semantics are not supported.",
    });
  }
  return parents[0];
}

function assertUnpublished(
  ctx: SdContext,
  oldTip: string,
  binding: Stream | undefined,
  headRef: string | null,
): void {
  const config = readEffectiveGitConfig(ctx.repoRoot);
  if (!config.ok) {
    throw publicationUnknown(`effective git configuration cannot be read: ${config.error}`);
  }
  const remotePrefix = "remote.";
  const remotes = new Set<string>();
  for (const key of config.values.keys()) {
    if (!key.startsWith(remotePrefix)) {
      continue;
    }
    const remainder = key.slice(remotePrefix.length);
    const dot = remainder.indexOf(".");
    if (dot > 0) {
      remotes.add(remainder.slice(0, dot));
    }
  }
  let authoritative: { remote: string; branch: string } | null = null;
  if (binding?.remoteBranch) {
    authoritative = { remote: binding.remote ?? "origin", branch: binding.remoteBranch };
  } else if (headRef?.startsWith("refs/heads/")) {
    const branch = headRef.slice("refs/heads/".length);
    const remote = config.values.get(`branch.${branch.toLowerCase()}.remote`)?.trim() || null;
    const merge = config.values.get(`branch.${branch.toLowerCase()}.merge`)?.trim() || null;
    if (remote && remote !== "." && merge?.startsWith("refs/heads/")) {
      authoritative = { remote, branch: merge.slice("refs/heads/".length) };
    }
  }
  if (!authoritative && remotes.size > 0) {
    throw publicationUnknown("configured remotes exist, but the active branch or stream has no authoritative upstream");
  }
  if (authoritative) {
    const { remote, branch } = authoritative;
    if (!remotes.has(remote.toLowerCase())) {
      throw publicationUnknown(`bound remote ${remote}/${branch} is not configured`);
    }
    if (!hasConfiguredOrigin(ctx, remote)) {
      throw publicationUnknown(`bound remote ${remote}/${branch} is not configured`);
    }
    let fetched: ReturnType<typeof fetchUpstream>;
    try {
      fetched = fetchUpstream(remote, branch, ctx.repoRoot);
    } catch (error) {
      throw publicationUnknown(
        `refresh of ${remote}/${branch} failed: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    if (fetched.kind === "fatal") {
      throw publicationUnknown(`refresh of ${remote}/${branch} failed: ${fetched.stderr.trim()}`);
    }
    if (fetched.kind === "ok" && fetched.tip) {
      try {
        const remoteType = pal.commit.catFileType(fetched.tip, ctx.repoRoot);
        if (remoteType.status !== 0 || remoteType.stdout.trim() !== "commit") {
          throw publicationUnknown(
            `refreshed ${remote}/${branch} points at unreadable object ${fetched.tip}`,
          );
        }
        if (pal.history.isAncestor(oldTip, fetched.tip, ctx.repoRoot)) {
          throw publishedTip(oldTip, `${remote}/${branch}`);
        }
      } catch (error) {
        if (error instanceof SodaError) {
          throw error;
        }
        throw publicationUnknown(
          `validation of refreshed ${remote}/${branch} failed: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
    }
  }

  for (const anchor of [binding?.lastPushedTip, binding?.pr?.lastSeenRemoteTip]) {
    if (!anchor) {
      continue;
    }
    try {
      const resolved = resolveCommit(anchor, ctx.repoRoot);
      if (!resolved) {
        throw publicationUnknown(`recorded publication anchor ${anchor} is unreadable`);
      }
      if (pal.history.isAncestor(oldTip, resolved, ctx.repoRoot)) {
        throw publishedTip(oldTip, `recorded publication anchor ${resolved}`);
      }
    } catch (error) {
      if (error instanceof SodaError) {
        throw error;
      }
      throw publicationUnknown(
        `validation of recorded publication anchor ${anchor} failed: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }

  let containing: ReturnType<typeof pal.refs.remoteBranchesContaining>;
  try {
    containing = pal.refs.remoteBranchesContaining(oldTip, ctx.repoRoot);
  } catch (error) {
    throw publicationUnknown(
      `remote-tracking reachability check failed: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (containing.status !== 0) {
    throw publicationUnknown(`remote-tracking reachability check failed: ${containing.stderr.trim()}`);
  }
  const remoteRefs = containing.stdout.split(/\r?\n/).map((entry) => entry.trim()).filter(Boolean);
  if (remoteRefs.length > 0) {
    throw publishedTip(oldTip, remoteRefs[0]);
  }
}

function publicationUnknown(detail: string): SodaError {
  return new SodaError({
    sdMessage: `soda: cannot prove the current tip is unpublished; ${detail}.`,
    hint: "Restore authoritative remote access and retry. There is no override.",
  });
}

function publishedTip(oldTip: string, evidence: string): SodaError {
  return new SodaError({
    sdMessage: `soda: cannot unsubmit ${oldTip}; it is published or reachable from ${evidence}.`,
    hint: "Create a new corrective commit instead. There is no override.",
  });
}

function deriveExpectedPaths(ctx: SdContext, parent: string, oldTip: string): UnsubmitExpectedPath[] {
  const diff = pal.diff.nameStatusZBetween(parent, oldTip, ctx.repoRoot);
  if (diff.status !== 0) {
    throw new SodaError({ sdMessage: `soda: cannot inspect ${parent}..${oldTip}: ${diff.stderr.trim()}` });
  }
  const parts = diff.stdout.split("\0");
  const expected: UnsubmitExpectedPath[] = [];
  for (let index = 0; index < parts.length - 1; index += 2) {
    const status = parts[index];
    const repoRel = parts[index + 1];
    if (!repoRel || (status !== "A" && status !== "M" && status !== "D")) {
      throw new Error(`unsupported unsubmit diff record ${JSON.stringify(status)} for ${JSON.stringify(repoRel)}`);
    }
    const action: UnsubmitExpectedPath["action"] =
      status === "A" ? "add" : status === "D" ? "delete" : "edit";
    const abs = path.join(ctx.repoRoot, ...repoRel.split("/"));
    const oldBlob = lookupBlobAt(oldTip, repoRel, ctx.repoRoot);
    const parentBlob = lookupBlobAt(parent, repoRel, ctx.repoRoot);
    if (
      (status === "A" && (oldBlob === null || parentBlob !== null)) ||
      (status === "M" && (oldBlob === null || parentBlob === null)) ||
      (status === "D" && (oldBlob !== null || parentBlob === null))
    ) {
      throw new Error(`inconsistent ${status} tree delta for ${repoRel} between ${parent} and ${oldTip}`);
    }
    expected.push({
      path: repoRel,
      action,
      oldBlob,
      parentBlob,
      type: resolveFileType(abs),
    });
  }
  return expected;
}

async function applyTransaction(ctx: SdContext, transaction: UnsubmitTransaction): Promise<UnsubmitResult> {
  assertPendingReconstructionPossible(transaction);
  const base = unsubmitBase(transaction);
  if (!unsubmitPhaseAtLeast(transaction, "ref-moved")) {
    assertWorktreeMatchesOldTip(ctx, transaction);
    assertIndexMatchesCommit(ctx, transaction, transaction.oldTip);
    const current = pal.history.revParse(transaction.targetRef, ctx.repoRoot);
    if (current === transaction.oldTip) {
      await awaitBarrier(ctx.workspaceDir, "unsubmit-after-ref-read-before-cas");
      try {
        pal.refs.updateRefCas(transaction.targetRef, base, transaction.oldTip, ctx.repoRoot);
      } catch (error) {
        throw recoverableFailure(
          transaction,
          `atomic move of ${transaction.targetRef} failed: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
    } else if (current !== base) {
      throw recoverableFailure(
        transaction,
        `target ref ${transaction.targetRef} is ${current ?? "missing"}, expected ${transaction.oldTip} or ${base}`,
      );
    }
    if (transaction.stream) {
      const head = readHeadDirect(ctx.repoRoot).sha;
      if (head === transaction.oldTip) {
        await awaitBarrier(ctx.workspaceDir, "unsubmit-after-head-read-before-cas");
        const moved = pal.refs.updateRefNoDeref("HEAD", base, ctx.repoRoot, transaction.oldTip);
        if (moved.status !== 0) {
          throw recoverableFailure(transaction, `failed to move detached HEAD: ${moved.stderr.trim()}`);
        }
      } else if (head !== base) {
        throw recoverableFailure(
          transaction,
          `detached HEAD is ${head ?? "missing"}, expected ${transaction.oldTip} or ${base}`,
        );
      }
    }
    advancePhase(ctx, transaction, "ref-moved");
    await awaitBarrier(ctx.workspaceDir, "unsubmit-after-ref-moved");
  }

  assertWorktreeMatchesOldTip(ctx, transaction);

  if (!unsubmitPhaseAtLeast(transaction, "index-restored")) {
    assertIndexMatchesCommit(ctx, transaction, transaction.oldTip);
    const reset = pal.index.readTree(base, { cwd: ctx.repoRoot });
    if (reset.status !== 0) {
      throw recoverableFailure(transaction, `failed to restore the index to ${base}: ${reset.stderr.trim()}`);
    }
    assertIndexMatchesCommit(ctx, transaction, base);
    advancePhase(ctx, transaction, "index-restored");
    await awaitBarrier(ctx.workspaceDir, "unsubmit-after-index-restored");
  }
  assertIndexMatchesCommit(ctx, transaction, base);

  if (!unsubmitPhaseAtLeast(transaction, "pending-recorded")) {
    await recordPending(ctx, transaction);
    advancePhase(ctx, transaction, "pending-recorded");
    await awaitBarrier(ctx.workspaceDir, "unsubmit-after-pending-recorded");
  }
  assertIndexMatchesCommit(ctx, transaction, base);

  if (!unsubmitPhaseAtLeast(transaction, "state-updated")) {
    await mutateState(ctx.workspaceDir, ctx.wtName, (state) => {
      if (state.lastKnownHEAD !== transaction.oldTip && state.lastKnownHEAD !== base) {
        throw recoverableFailure(
          transaction,
          `workspace lastKnownHEAD is ${state.lastKnownHEAD ?? "missing"}, expected ${transaction.oldTip} or ${base}`,
        );
      }
      state.lastKnownHEAD = base;
      state.lastReconcileAt = new Date().toISOString();
    });
    if (transaction.stream) {
      await mutateStreams(ctx.workspaceDir, (state) => {
        const stream = state.streams[transaction.stream!];
        if (!stream) {
          throw recoverableFailure(transaction, `stream metadata for ${transaction.stream} is missing`);
        }
        if (stream.tip === transaction.oldTip) {
          recordTipHistory(stream, "unsubmit", base, transaction.oldTip);
        } else if (stream.tip !== base) {
          throw recoverableFailure(
            transaction,
            `stream metadata tip is ${stream.tip ?? "missing"}, expected ${transaction.oldTip} or ${base}`,
          );
        }
        stream.tip = base;
      });
    }
    advancePhase(ctx, transaction, "state-updated");
    await awaitBarrier(ctx.workspaceDir, "unsubmit-after-state-updated");
  }
  assertIndexMatchesCommit(ctx, transaction, base);

  if (!unsubmitPhaseAtLeast(transaction, "complete")) {
    assertPendingMatches(ctx, transaction);
    advancePhase(ctx, transaction, "complete");
  }

  return resultFor(transaction);
}

function assertWorktreeMatchesOldTip(ctx: SdContext, transaction: UnsubmitTransaction): void {
  const expectedPaths = new Set(transaction.expected.map((entry) => entry.path));
  const expectedFoldedPaths = new Set(transaction.expected.map((entry) => entry.path.toLowerCase()));
  for (const expected of transaction.expected) {
    const abs = path.join(ctx.repoRoot, ...expected.path.split("/"));
    if (expected.oldBlob === null) {
      if (worktreePathExistsExact(ctx.repoRoot, expected.path)) {
        throw recoverableFailure(transaction, `expected deleted path ${expected.path} to remain absent`);
      }
      continue;
    }
    if (!worktreePathExistsExact(ctx.repoRoot, expected.path)) {
      throw recoverableFailure(transaction, `expected ${expected.path} from old tip ${transaction.oldTip} is missing`);
    }
    const actual = pal.objects.hashObjectForPathNoWrite(fs.readFileSync(abs), ctx.repoRoot, expected.path);
    if (actual !== expected.oldBlob) {
      throw recoverableFailure(transaction, `worktree path ${expected.path} no longer matches old tip ${transaction.oldTip}`);
    }
  }
  const status = pal.index.statusFull(ctx.repoRoot);
  if (status.status !== 0) {
    throw recoverableFailure(transaction, `cannot inspect the recovering worktree: ${status.stderr.trim()}`);
  }
  for (const record of statusRecordsWithoutPhantoms(ctx.repoRoot, status.stdout)) {
    const repoRel = record.slice(3);
    const foldedMatch = expectedFoldedPaths.has(repoRel.toLowerCase())
      && transaction.expected.some((entry) => (
        entry.path.toLowerCase() === repoRel.toLowerCase()
        && worktreePathsReferToSameEntry(ctx.repoRoot, entry.path, repoRel)
      ));
    if (!expectedPaths.has(repoRel) && !foldedMatch) {
      throw recoverableFailure(transaction, `unexpected worktree or index change ${repoRel} appeared during recovery`);
    }
  }
}

export function worktreePathExistsExact(repoRoot: string, repoRel: string): boolean {
  let current = repoRoot;
  for (const segment of repoRel.split("/")) {
    let entries: string[];
    try {
      entries = fs.readdirSync(current);
    } catch {
      return false;
    }
    const exact = entries.find((entry) => entry === segment);
    if (!exact) {
      return false;
    }
    current = path.join(current, exact);
  }
  return fs.existsSync(current);
}

export function worktreePathsReferToSameEntry(repoRoot: string, left: string, right: string): boolean {
  if (left.toLowerCase() !== right.toLowerCase()) {
    return false;
  }
  try {
    const leftAbs = path.join(repoRoot, ...left.split("/"));
    const rightAbs = path.join(repoRoot, ...right.split("/"));
    if (!fs.existsSync(leftAbs) || !fs.existsSync(rightAbs)) {
      return false;
    }
    return resolveUniqueCaseFoldedPath(repoRoot, left) === resolveUniqueCaseFoldedPath(repoRoot, right);
  } catch {
    return false;
  }
}

function resolveUniqueCaseFoldedPath(repoRoot: string, repoRel: string): string {
  let current = repoRoot;
  const resolved: string[] = [];
  for (const segment of repoRel.split("/")) {
    const matches = fs.readdirSync(current).filter((entry) => entry.toLowerCase() === segment.toLowerCase());
    if (matches.length !== 1) {
      throw new Error(`ambiguous case-folded path ${repoRel}`);
    }
    resolved.push(matches[0]);
    current = path.join(current, matches[0]);
  }
  return resolved.join("/");
}

function assertIndexMatchesCommit(ctx: SdContext, transaction: UnsubmitTransaction, commit: string): void {
  const indexTree = pal.index.writeTree({ cwd: ctx.repoRoot });
  if (indexTree.status !== 0) {
    throw recoverableFailure(transaction, `cannot snapshot the git index: ${indexTree.stderr.trim()}`);
  }
  const expectedTree = pal.history.revParse(`${commit}^{tree}`, ctx.repoRoot);
  if (!expectedTree) {
    throw recoverableFailure(transaction, `cannot resolve tree for ${commit}`);
  }
  if (indexTree.stdout.trim() !== expectedTree) {
    throw recoverableFailure(transaction, `git index does not exactly match ${commit}`);
  }
}

async function recordPending(ctx: SdContext, transaction: UnsubmitTransaction): Promise<void> {
  const changelistId = unsubmitChangelist(transaction);
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const existing = Object.entries(state.changelists).flatMap(([cl, changelist]) =>
      changelist.files.map((file) => ({ cl, file })));
    if (existing.length > 0) {
      assertPendingEntries(transaction, existing);
      return;
    }
    if (changelistId === null) {
      if (transaction.expected.length > 0) {
        throw recoverableFailure(transaction, "transaction has expected paths but no changelist");
      }
      return;
    }
    const changelist = ensureChangelist(state, changelistId);
    const now = new Date().toISOString();
    changelist.description = `Unsubmit of ${transaction.oldTip}.`;
    changelist.files = transaction.expected.map((expected) => {
      const abs = path.join(ctx.repoRoot, ...expected.path.split("/"));
      return {
        workspacePath: abs,
        depotPath: toDepotPath(abs, ctx),
        action: expected.action,
        type: expected.type,
        haveRev: expected.parentBlob ?? "0",
        openedAt: now,
      };
    });
    changelist.updatedAt = now;
  });
  assertPendingMatches(ctx, transaction);
}

function assertPendingMatches(ctx: SdContext, transaction: UnsubmitTransaction): void {
  const changelistId = unsubmitChangelist(transaction);
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const existing = Object.entries(pending.changelists).flatMap(([cl, changelist]) =>
    changelist.files.map((file) => ({ cl, file })));
  assertPendingEntries(transaction, existing);
  if (changelistId !== null && !pending.changelists[changelistId]) {
    throw recoverableFailure(transaction, `pending changelist ${changelistId} is missing`);
  }
}

function assertPendingEntries(
  transaction: UnsubmitTransaction,
  existing: Array<{ cl: string; file: { depotPath: string; action: OpenAction } }>,
): void {
  const changelistId = unsubmitChangelist(transaction);
  if (changelistId === null) {
    if (transaction.expected.length === 0 && existing.length === 0) {
      return;
    }
    throw recoverableFailure(transaction, "transaction has expected paths but no changelist");
  }
  const expected = transaction.expected
    .map((entry) => `${changelistId}\0${entry.path}\0${entry.action}`)
    .sort();
  const actual = existing
    .map((entry) => `${entry.cl}\0${depotToRepoRel(entry.file.depotPath)}\0${entry.file.action}`)
    .sort();
  if (expected.length !== actual.length || expected.some((entry, index) => entry !== actual[index])) {
    throw recoverableFailure(
      transaction,
      `pending reconstruction is incomplete or contains unexpected paths; expected ${expected.length}, found ${actual.length}`,
    );
  }
}

function advancePhase(ctx: SdContext, transaction: UnsubmitTransaction, phase: UnsubmitPhase): void {
  transaction.phase = phase;
  writeUnsubmitTransaction(ctx.workspaceDir, ctx.wtName, transaction);
}

function transactionMatchesAppliedState(ctx: SdContext, transaction: UnsubmitTransaction): boolean {
  assertPendingReconstructionPossible(transaction);
  const base = unsubmitBase(transaction);
  const target = pal.history.revParse(transaction.targetRef, ctx.repoRoot);
  const head = readHeadDirect(ctx.repoRoot).sha;
  if (target !== base || head !== base) {
    return false;
  }
  try {
    assertWorktreeMatchesOldTip(ctx, transaction);
    assertIndexMatchesCommit(ctx, transaction, base);
    assertPendingMatches(ctx, transaction);
    return true;
  } catch {
    return false;
  }
}

function assertPendingReconstructionPossible(transaction: UnsubmitTransaction): void {
  if (unsubmitChangelist(transaction) === null && transaction.expected.length > 0) {
    throw recoverableFailure(transaction, "transaction has expected paths but no changelist");
  }
}

function recoverableFailure(transaction: UnsubmitTransaction, detail: string): SodaError {
  return new SodaError({
    sdMessage: `soda: unsubmit operation ${transaction.operationId} is incomplete: ${detail}.`,
    hint: `Inspect with 'sd recovery scan'. The old tip remains at ${transaction.recoveryRef}; fix the reported state, then run 'sd unsubmit' to resume.`,
  });
}

function resultFor(transaction: UnsubmitTransaction): UnsubmitResult {
  const reopened = { add: 0, edit: 0, delete: 0, total: transaction.expected.length };
  for (const entry of transaction.expected) {
    reopened[entry.action] += 1;
  }
  return {
    operationId: transaction.operationId,
    oldTip: transaction.oldTip,
    newTip: unsubmitBase(transaction),
    parent: unsubmitBase(transaction),
    changelist: unsubmitChangelist(transaction),
    recoveryRef: transaction.recoveryRef,
    reopened,
  };
}
