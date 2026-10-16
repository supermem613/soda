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

export interface UnsubmitRangeResult {
  operationId: string;
  mode: "range";
  dryRun: boolean;
  base: string;
  oldTip: string;
  newTip: string | null;
  removedCommits: number;
  changelist: string | null;
  recoveryRef: string | null;
  reopened: {
    add: number;
    edit: number;
    delete: number;
    total: number;
  };
  previewBlockers?: UnsubmitPreviewBlocker[];
}

export interface UnsubmitOptions {
  all?: boolean;
  dryRun?: boolean;
}

interface UnsubmitRangePlan {
  base: string;
  oldTip: string;
  removedCommits: string[];
  expected: UnsubmitExpectedPath[];
}

interface UnsubmitPreviewBlocker {
  kind: "staged-index";
  path: string;
}

export function registerUnsubmit(globals: SdGlobalOpts) {
  return async (cmdOpts: UnsubmitOptions = {}) =>
    runDiagnosticCommand("unsubmit", globals, (ctx) =>
      guardedMutation(ctx.workspaceDir, ctx.wtName, "unsubmitting", () => unsubmitCurrentHead(ctx, cmdOpts)),
    { unsubmitRecoveryAccess: "current-worktree" }, "exclusive-command");
}

export async function unsubmitCurrentHead(
  ctx: SdContext,
  options: UnsubmitOptions = {},
): Promise<StructuredResult<UnsubmitResult | UnsubmitRangeResult>> {
  if (options.dryRun && !options.all) {
    throw new SodaError({
      sdMessage: "soda: -n requires -a.",
      hint: "Run 'sd unsubmit -a -n' to preview an unsubmit range.",
    });
  }

  const existing = readUnsubmitTransaction(ctx.workspaceDir, ctx.wtName);
  if (existing && (existing.phase !== "complete" || transactionMatchesAppliedState(ctx, existing))) {
    if (options.dryRun) {
      throw new SodaError({
        sdMessage: "soda: cannot preview while an unsubmit transaction exists.",
        hint: "Run 'sd unsubmit' to resume or complete the existing recovery transaction first.",
      });
    }
    return new StructuredResult("unsubmit", await applyTransaction(ctx, existing));
  }

  const previewBlockers = options.dryRun && options.all
    ? inspectPreviewStart(ctx)
    : null;
  if (!previewBlockers) {
    assertCleanStart(ctx);
  }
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

  if (options.all) {
    const plan = prepareRangePlan(ctx, head.sha, binding, head.ref);
    const operationId = crypto.randomUUID();
    if (options.dryRun) {
      return new StructuredResult(
        "unsubmit",
        rangeResult(plan, operationId, true, null, null, previewBlockers ?? []),
      );
    }

    const changelist = plan.expected.length > 0
      ? await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix)
      : null;
    const recoveryRef = `refs/sd/recovery/unsubmit/${operationId}`;
    const createdAt = new Date().toISOString();
    const recovery = pal.refs.updateRef(recoveryRef, head.sha, ctx.repoRoot);
    if (recovery.status !== 0) {
      throw new SodaError({
        sdMessage: `soda: failed to create unsubmit recovery ref: ${recovery.stderr.trim()}`,
      });
    }

    const transaction: UnsubmitTransaction = {
      version: 2,
      operationId,
      mode: "range",
      base: plan.base,
      removedCommits: plan.removedCommits.length,
      expected: plan.expected,
      changelist,
      recoveryRef,
      targetRef,
      stream: onNamedStream ? stream : null,
      oldTip: head.sha,
      phase: "prepared",
      createdAt,
      updatedAt: createdAt,
    };
    writeUnsubmitTransaction(ctx.workspaceDir, ctx.wtName, transaction);
    await awaitBarrier(ctx.workspaceDir, "unsubmit-after-prepared");
    return new StructuredResult("unsubmit", await applyTransaction(ctx, transaction));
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

function prepareRangePlan(
  ctx: SdContext,
  oldTip: string,
  binding: Stream | undefined,
  headRef: string | null,
): UnsubmitRangePlan {
  const authoritativeTip = resolveAuthoritativeTip(ctx, binding, headRef);
  if (authoritativeTip === oldTip) {
    throw new SodaError({
      sdMessage: `soda: cannot unsubmit range because HEAD ${oldTip} already equals the authoritative upstream ${authoritativeTip}.`,
    });
  }
  const mergeBase = pal.history.mergeBase(oldTip, authoritativeTip, ctx.repoRoot);
  if (mergeBase.status !== 0) {
    throw rangeValidationUnknown(
      `cannot derive the merge base of HEAD ${oldTip} and authoritative upstream ${authoritativeTip}: ${mergeBase.stderr.trim()}`,
    );
  }
  const base = mergeBase.stdout.trim();
  if (!base) {
    throw rangeValidationUnknown(
      `HEAD ${oldTip} and authoritative upstream ${authoritativeTip} have no common ancestor`,
    );
  }
  if (base === oldTip) {
    throw new SodaError({
      sdMessage: `soda: cannot unsubmit range because HEAD ${oldTip} has no unpublished commits after merge base ${base}.`,
    });
  }

  const removedCommits = enumerateRemovedCommits(ctx, base, oldTip);
  assertRangeUnpublished(ctx, removedCommits, authoritativeTip, binding);
  const expected = deriveExpectedPaths(ctx, base, oldTip);
  return { base, oldTip, removedCommits, expected };
}

function resolveAuthoritativeTip(
  ctx: SdContext,
  binding: Stream | undefined,
  headRef: string | null,
): string {
  const config = readEffectiveGitConfig(ctx.repoRoot);
  if (!config.ok) {
    throw rangeValidationUnknown(`effective git configuration cannot be read: ${config.error}`);
  }
  const remotes = configuredRemotes(config.values);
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
  if (!authoritative) {
    throw rangeValidationUnknown("the active stream or attached branch has no authoritative upstream");
  }

  const { remote, branch } = authoritative;
  if (!remotes.has(remote.toLowerCase()) || !hasConfiguredOrigin(ctx, remote)) {
    throw rangeValidationUnknown(`authoritative upstream ${remote}/${branch} is not configured`);
  }

  let fetched: ReturnType<typeof fetchUpstream>;
  try {
    fetched = fetchUpstream(remote, branch, ctx.repoRoot);
  } catch (error) {
    throw rangeValidationUnknown(
      `refresh of ${remote}/${branch} failed: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (fetched.kind === "missing") {
    throw rangeValidationUnknown(`refresh of ${remote}/${branch} found no branch tip`);
  }
  if (fetched.kind === "fatal") {
    throw rangeValidationUnknown(`refresh of ${remote}/${branch} failed: ${fetched.stderr.trim()}`);
  }
  if (!fetched.tip) {
    throw rangeValidationUnknown(`refresh of ${remote}/${branch} returned no readable branch tip`);
  }
  const remoteType = pal.commit.catFileType(fetched.tip, ctx.repoRoot);
  if (remoteType.status !== 0 || remoteType.stdout.trim() !== "commit") {
    throw rangeValidationUnknown(
      `refreshed ${remote}/${branch} points at unreadable object ${fetched.tip}`,
    );
  }
  return fetched.tip;
}

function configuredRemotes(values: ReadonlyMap<string, string>): Set<string> {
  const remotes = new Set<string>();
  for (const key of values.keys()) {
    if (!key.startsWith("remote.")) {
      continue;
    }
    const remainder = key.slice("remote.".length);
    const dot = remainder.indexOf(".");
    if (dot > 0) {
      remotes.add(remainder.slice(0, dot));
    }
  }
  return remotes;
}

function enumerateRemovedCommits(ctx: SdContext, base: string, oldTip: string): string[] {
  const pending = [oldTip];
  const visited = new Set<string>();
  const removed: string[] = [];
  while (pending.length > 0) {
    const commit = pending.pop()!;
    if (visited.has(commit)) {
      continue;
    }
    visited.add(commit);
    const type = pal.commit.catFileType(commit, ctx.repoRoot);
    if (type.status !== 0 || type.stdout.trim() !== "commit") {
      throw rangeValidationUnknown(`removed commit ${commit} is unreadable`);
    }
    if (commit === base) {
      continue;
    }
    let reachableFromBase: boolean;
    try {
      reachableFromBase = pal.history.isAncestor(commit, base, ctx.repoRoot);
    } catch (error) {
      throw rangeValidationUnknown(
        `cannot verify whether removed commit ${commit} is reachable from base ${base}: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    if (reachableFromBase) {
      continue;
    }
    removed.push(commit);
    assertRemoteTrackingUnpublished(ctx, commit);
    const parents = pal.commit.revListParents(commit, ctx.repoRoot);
    if (parents.status !== 0) {
      throw rangeValidationUnknown(
        `cannot inspect parents for removed commit ${commit}: ${parents.stderr.trim()}`,
      );
    }
    const fields = parents.stdout.trim().split(/\s+/).filter(Boolean);
    if (fields.length === 0 || fields[0] !== commit) {
      throw rangeValidationUnknown(`cannot read the complete parent list for removed commit ${commit}`);
    }
    pending.push(...fields.slice(1));
  }
  return removed;
}

function assertRangeUnpublished(
  ctx: SdContext,
  removedCommits: string[],
  authoritativeTip: string,
  binding: Stream | undefined,
): void {
  const config = readEffectiveGitConfig(ctx.repoRoot);
  if (!config.ok) {
    throw publicationUnknown(`effective git configuration cannot be read: ${config.error}`);
  }

  for (const commit of removedCommits) {
    let onAuthoritativeTip: boolean;
    try {
      onAuthoritativeTip = pal.history.isAncestor(commit, authoritativeTip, ctx.repoRoot);
    } catch (error) {
      throw publicationUnknown(
        `validation of refreshed authoritative tip failed for ${commit}: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    if (onAuthoritativeTip) {
      throw publishedTip(commit, "the freshly fetched authoritative upstream");
    }

    for (const anchor of [binding?.lastPushedTip, binding?.pr?.lastSeenRemoteTip]) {
      if (!anchor) {
        continue;
      }
      const resolved = resolveCommit(anchor, ctx.repoRoot);
      if (!resolved) {
        throw publicationUnknown(`recorded publication anchor ${anchor} is unreadable`);
      }
      let onAnchor: boolean;
      try {
        onAnchor = pal.history.isAncestor(commit, resolved, ctx.repoRoot);
      } catch (error) {
        throw publicationUnknown(
          `validation of recorded publication anchor ${anchor} failed: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
      if (onAnchor) {
        throw publishedTip(commit, `recorded publication anchor ${resolved}`);
      }
    }

  }
}

function assertRemoteTrackingUnpublished(ctx: SdContext, commit: string): void {
  let containing: ReturnType<typeof pal.refs.remoteBranchesContaining>;
  try {
    containing = pal.refs.remoteBranchesContaining(commit, ctx.repoRoot);
  } catch (error) {
    throw publicationUnknown(
      `remote-tracking reachability check failed for ${commit}: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (containing.status !== 0) {
    throw publicationUnknown(
      `remote-tracking reachability check failed for ${commit}: ${containing.stderr.trim()}`,
    );
  }
  const remoteRefs = containing.stdout.split(/\r?\n/).map((entry) => entry.trim()).filter(Boolean);
  if (remoteRefs.length > 0) {
    throw publishedTip(commit, remoteRefs[0]);
  }
}

function rangeValidationUnknown(detail: string): SodaError {
  return new SodaError({
    sdMessage: `soda: cannot safely derive the authoritative unsubmit range; ${detail}.`,
    hint: "Restore authoritative remote access and retry. There is no override.",
  });
}

function inspectPreviewStart(ctx: SdContext): UnsubmitPreviewBlocker[] {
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
  const blockers: UnsubmitPreviewBlocker[] = [];
  let hasUntracked = false;
  let hasUnstaged = false;
  for (const entry of entries) {
    const xy = entry.slice(0, 2);
    const repoRel = entry.slice(3);
    const staleDelete = isVerifiedAutomaticStaleDelete(ctx, xy, repoRel);
    const orphanedIndex = isOrphanedIndexEntry(ctx, xy, repoRel);
    if (xy === "??") {
      hasUntracked = true;
    } else {
      if (xy[0] !== " " && !staleDelete) {
        blockers.push({ kind: "staged-index", path: repoRel });
      }
      if (xy[1] !== " " && !orphanedIndex) {
        hasUnstaged = true;
      }
    }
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
  return blockers;
}

function isVerifiedAutomaticStaleDelete(ctx: SdContext, xy: string, repoRel: string): boolean {
  return xy[0] === "D"
    && xy[1] === " "
    && lookupBlobAt("HEAD", repoRel, ctx.repoRoot) === null
    && !worktreePathExistsExact(ctx.repoRoot, repoRel);
}

function isOrphanedIndexEntry(ctx: SdContext, xy: string, repoRel: string): boolean {
  return xy[0] !== " "
    && xy[1] === "D"
    && !worktreePathExistsExact(ctx.repoRoot, repoRel)
    && lookupBlobAt("HEAD", repoRel, ctx.repoRoot) === null;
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

async function applyTransaction(
  ctx: SdContext,
  transaction: UnsubmitTransaction,
): Promise<UnsubmitResult | UnsubmitRangeResult> {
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

function rangeResult(
  plan: UnsubmitRangePlan,
  operationId: string,
  dryRun: boolean,
  changelist: string | null,
  recoveryRef: string | null,
  previewBlockers?: UnsubmitPreviewBlocker[],
): UnsubmitRangeResult {
  const reopened = { add: 0, edit: 0, delete: 0, total: plan.expected.length };
  for (const entry of plan.expected) {
    reopened[entry.action] += 1;
  }
  const result: UnsubmitRangeResult = {
    operationId,
    mode: "range",
    dryRun,
    base: plan.base,
    oldTip: plan.oldTip,
    newTip: dryRun ? null : plan.base,
    removedCommits: plan.removedCommits.length,
    changelist,
    recoveryRef,
    reopened,
  };
  if (dryRun) {
    result.previewBlockers = previewBlockers ?? [];
  }
  return result;
}

function resultFor(transaction: UnsubmitTransaction): UnsubmitResult | UnsubmitRangeResult {
  if (transaction.version === 2) {
    const plan: UnsubmitRangePlan = {
      base: transaction.base,
      oldTip: transaction.oldTip,
      removedCommits: Array.from({ length: transaction.removedCommits }, () => ""),
      expected: transaction.expected,
    };
    return rangeResult(plan, transaction.operationId, false, transaction.changelist, transaction.recoveryRef);
  }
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
