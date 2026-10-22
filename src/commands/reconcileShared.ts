import { fs } from "../platform/hostFs.js";
import path from "node:path";
import crypto from "node:crypto";
import { resolveRepoHooksPath } from "../platform/proc.js";
import { ResultSet, type ResultField } from "../domain/ResultSet.js";
import { isRuntimeNumber } from "../domain/runtime-type.js";
import { SodaError } from "../errors.js";
import { hasConfiguredOrigin, type SdContext } from "../context.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { revParse, revListCount, countCommits, isAncestor } from "../git/plumbing.js";
import { writeWorktreeFiltered } from "../git/materialize.js";
import { mutateState, readPending } from "../workspace/pending.js";
import { readStreams, currentStream, mutateStreams, reviewRef, updateStreamPrBinding } from "../workspace/streams.js";
import { scratchIndexPath, ensureRepoLayout } from "../workspace/paths.js";
import { withLock } from "../workspace/locks.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { readHeadBlob, readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { activeSidequestFor, remoteCommandBlockedInSidequest } from "../sidequest/active.js";
import { hasConflictMarkers } from "../git/conflictMarkers.js";
import { depotToRepoRel } from "../domain/depotPath.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { awaitConflictBarrier } from "../workspace/conflictBarrier.js";
import { healCarriedConflicts } from "./conflictHeal.js";
import { mergeTips } from "../merge/mergeTips.js";
import { mergeCommits, buildTree } from "../merge/mergeCommits.js";
import type { CleanWrite, MergeConflictRecord } from "../merge/mergeCommits.js";
import { applyFileMode } from "../merge/fileMode.js";
import { pruneEmptyDirs } from "../util/pruneEmptyDirs.js";
import { writeMergeTransactionDirect, mergeTransactionExists, readMergeTransaction } from "../workspace/mergeTransaction.js";
import { readResolutionCache, lookupInCache } from "../workspace/resolutionCache.js";
import { preResolveChunks } from "../merge/chunkRerere.js";
import { autoDiscoverPending } from "../reconcile/autoDiscovery.js";
import { healPhantomDirtyPaths } from "../reconcile/phantomHeal.js";
import {
  readCarryJournal,
  writeCarryJournal,
  deleteCarryJournal,
  carryJournalExists,
  withCarryGuard,
  type CarryJournal,
  type CarryJournalFile,
} from "../workspace/carryJournal.js";
import type { CarryConflict, SideRef, MergeTransaction, ConflictOrigin, ChunkDecision } from "../domain/types.js";
import {
  reconcileBranch,
  fetchUpstream,
  fetchUpstreamAsync,
  pushFfAsync,
  pushFailedMessage,
  ReconcileError,
  inspectReconcilePlan,
  type ReconcileOutcome,
} from "../git/divergence.js";
import { updateRefCas } from "../git/refs.js";
import { ConfigResolver } from "../config/resolver.js";
import type { ProgressEvent } from "../cli/progress.js";
import { runLifecycleHook, lifecycleHooksEnabled, type LifecycleHookEntry } from "../git/lifecycleHooks.js";
import { finalizeMerge } from "./submit.js";
import { isObjectOrNull } from "../domain/runtime-type.js";
import type { JsonValue } from "../domain/json.js";

/**
 * Fast-forward the working tree to `theirs`, tolerating phantom-dirty paths.
 *
 * Under `core.autocrlf=true` a committed blob normalized to LF can leave the
 * worktree byte-different while its filtered content still equals HEAD. Native
 * `git merge --ff-only` refuses to advance across such a path when the incoming
 * commit also touches it, even though no real edit would be lost. Heal known
 * phantoms first (FS status + smudge) so the common path pays one merge spawn,
 * not fail+heal+retry. Keep a single post-fail heal+retry for detection gaps.
 * When nothing was healed after a failed merge, return git's own result so a
 * genuine obstruction still fails loudly.
 */
async function fastForwardHealingPhantoms(theirs: string, repoRoot: string) {
  healPhantomDirtyPaths(repoRoot);
  const ff = await pal.merge.mergeFfOnly(theirs, repoRoot);
  if (ff.status === 0) {
    return ff;
  }
  const healed = healPhantomDirtyPaths(repoRoot);
  if (healed.length === 0) {
    return ff;
  }
  return pal.merge.mergeFfOnly(theirs, repoRoot);
}

/**
 * Shared reconcile driver for `sd pull` (publish=false) and `sd sync`
 * (publish=true). Both fetch the upstream, union append-only / disjoint-path
 * divergence, and fast-forward the working tree to the reconciled tip; sync
 * additionally publishes with a compare-and-swap push, retried under
 * contention. The single difference is whether the reconciled tip is pushed.
 */

export interface ReconcileRunOpts {
  publish: boolean;
  force: boolean;
  preview: boolean;
  /**
   * Fetch remote-tracking refs and stop. HEAD, the working tree, streams, and
   * drift state are never touched, and nothing is published. The structured
   * substitute for a bare `git fetch`.
   */
  fetchOnly?: boolean;
  remote?: string;
  remoteExplicit?: boolean;
  /** Command name for messages and the ResultSet ("pull" or "sync"). */
  label: string;
  /** `sd pull <branch>`: the remote branch to adopt/integrate + bind a stream to. */
  streamBranch?: string;
  onProgress?: (event: ProgressEvent) => void;
  allowSidequestNamedStream?: boolean;
  /** Mark bound-sidequest sync merges for remote publication by `sd continue`. */
  publishOnContinue?: boolean;
  noHooks?: boolean;
  hookEntries?: LifecycleHookEntry[];
}

export function shouldIncludeLifecycleHookEnvelope(cwd: string | undefined = process.cwd(), hookName = "post-merge"): boolean {
  const target = cwd ?? process.cwd();
  if (!target || !fs.existsSync(target)) {
    return false;
  }
  const hooksDir = resolveRepoHooksPath(target);
  return fs.existsSync(path.join(hooksDir, hookName));
}

function recordHookEntry(
  ctx: SdContext,
  opts: { preview?: boolean; noHooks?: boolean; hookEntries?: LifecycleHookEntry[] },
): void {
  if (!opts.hookEntries || opts.preview || opts.noHooks || !shouldIncludeLifecycleHookEnvelope(ctx.repoRoot)) {
    return;
  }
  // Git's contract for post-merge is parity with the hook boundary: it receives exactly one squash-flag argument, and this boundary runs only after a non-squash fast-forward, so the value is "0".
  opts.hookEntries.push(runLifecycleHook(ctx.repoRoot, "post-merge", ["0"], {
    configEnabled: lifecycleHooksEnabled({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir }),
  }));
}

type LifecycleEnvelopePayload = {
  ok: boolean;
  command: string;
  schemaVersion: number;
  timingMs: number;
  data: { hooks?: LifecycleHookEntry[] };
  status?: string;
  warning?: string;
};

export function buildLifecycleEnvelope(command: string, hookEntries: LifecycleHookEntry[], cwd?: string, hookName = "post-merge"): string {
  const warning = hookEntries.find((entry) => entry.ran && entry.exitCode !== 0);
  const payload: LifecycleEnvelopePayload = {
    ok: true,
    command,
    schemaVersion: 2,
    timingMs: Math.round(performance.now()),
    data: shouldIncludeLifecycleHookEnvelope(cwd, hookName) ? { hooks: hookEntries } : {},
  };
  if (shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
    payload.status = "ok";
  }
  if (warning && shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
    payload.warning = `${warning.hook} hook exited ${warning.exitCode}`;
  }
  return `${JSON.stringify(payload)}\n`;
}

function attachHookData<TUnparsed>(data: TUnparsed, hookEntries: LifecycleHookEntry[], cwd?: string, hookName = "post-merge") {
  if (!shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
    return data !== null && isObjectOrNull(data) ? data : {};
  }
  if (Array.isArray(data)) {
    type HookArrayEnvelope = {
      hooks: LifecycleHookEntry[];
      length: number;
      [key: string]: LifecycleHookEntry[] | number | JsonValue;
    };
    const merged: HookArrayEnvelope = { hooks: hookEntries, length: data.length };
    for (let index = 0; index < data.length; index += 1) {
      merged[String(index)] = /* SAFETY: asserted as JsonValue. */ data[index] as JsonValue;
    }
    return merged;
  }
  if (data && isObjectOrNull(data)) {
    return { ...(data), hooks: hookEntries };
  }
  return { hooks: hookEntries };
}

export function buildLifecycleEnvelopeFromBase(command: string, baseEnvelope: string, hookEntries: LifecycleHookEntry[], cwd?: string, hookName = "post-merge"): string {
  const warning = hookEntries.find((entry) => entry.ran && entry.exitCode !== 0);
  const candidate = baseEnvelope
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .pop();
  try {
    const parsed = JSON.parse(candidate ?? baseEnvelope.trim());
    const payload = {
      ...parsed,
      data: attachHookData(parsed.data, hookEntries, cwd, hookName),
    };
    if (shouldIncludeLifecycleHookEnvelope(cwd, hookName) && parsed.ok === true) {
      payload.status = "ok";
    }
    if (warning && shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
      payload.warning = `${warning.hook} hook exited ${warning.exitCode}`;
    }
    return `${JSON.stringify(payload)}\n`;
  } catch {
    return buildLifecycleEnvelope(command, hookEntries, cwd, hookName);
  }
}

export async function runReconcile(ctx: SdContext, opts: ReconcileRunOpts): Promise<ResultSet> {
  const perf = ctx.globals.perf;
  if (!perf) {
    return withCarryGuard(ctx.workspaceDir, ctx.wtName, () => runReconcileInner(ctx, opts));
  }
  const phaseName = `${opts.label}:reconcile`;
  perf.startSpan(phaseName);
  try {
    const result = await withCarryGuard(ctx.workspaceDir, ctx.wtName, () => runReconcileInner(ctx, opts));
    perf.endSpan(phaseName, reconcilePerfPayload(result));
    return result;
  } catch (error) {
    perf.endSpan(phaseName, { outcome: "error" });
    throw error;
  }
}

interface ReconcilePerfPayload {
  outcome: "success";
  resultRecords: number;
  ahead?: number;
  behind?: number;
  unionedPaths?: number;
  integratedPaths?: number;
  conflictPaths?: number;
}

function reconcilePerfPayload(result: ResultSet): ReconcilePerfPayload {
  const payload: ReconcilePerfPayload = {
    outcome: "success",
    resultRecords: result.records.length,
  };
  let ahead = 0;
  let behind = 0;
  let explicitUnionedPaths = 0;
  let explicitIntegratedPaths = 0;
  let explicitConflictPaths = 0;
  let scalarUnionedPaths = 0;
  let scalarIntegratedPaths = 0;
  let scalarConflictPaths = 0;
  let hasAhead = false;
  let hasBehind = false;
  let hasExplicitUnionedPaths = false;
  let hasExplicitIntegratedPaths = false;
  let hasExplicitConflictPaths = false;
  let hasScalarUnionedPaths = false;
  let hasScalarIntegratedPaths = false;
  let hasScalarConflictPaths = false;

  for (const record of result.records) {
    for (const field of record.fields) {
      switch (field.tag) {
        case "unionPath":
          explicitUnionedPaths += 1;
          hasExplicitUnionedPaths = true;
          continue;
        case "integratedPath":
          explicitIntegratedPaths += 1;
          hasExplicitIntegratedPaths = true;
          continue;
        case "conflictPath":
          explicitConflictPaths += 1;
          hasExplicitConflictPaths = true;
          continue;
      }
      if (!isRuntimeNumber(field.value)) {
        continue;
      }
      switch (field.tag) {
        case "ahead":
          ahead += field.value;
          hasAhead = true;
          break;
        case "behind":
          behind += field.value;
          hasBehind = true;
          break;
        case "unioned":
          scalarUnionedPaths += field.value;
          hasScalarUnionedPaths = true;
          break;
        case "integrated":
          scalarIntegratedPaths += field.value;
          hasScalarIntegratedPaths = true;
          break;
        case "conflicts":
          scalarConflictPaths += field.value;
          hasScalarConflictPaths = true;
          break;
      }
    }
  }

  if (hasAhead) {
    payload.ahead = ahead;
  }
  if (hasBehind) {
    payload.behind = behind;
  }
  if (hasExplicitUnionedPaths) {
    payload.unionedPaths = explicitUnionedPaths;
  } else if (hasScalarUnionedPaths) {
    payload.unionedPaths = scalarUnionedPaths;
  }
  if (hasExplicitIntegratedPaths) {
    payload.integratedPaths = explicitIntegratedPaths;
  } else if (hasScalarIntegratedPaths) {
    payload.integratedPaths = scalarIntegratedPaths;
  }
  if (hasExplicitConflictPaths) {
    payload.conflictPaths = explicitConflictPaths;
  } else if (hasScalarConflictPaths) {
    payload.conflictPaths = scalarConflictPaths;
  }
  return payload;
}

async function runReconcileInner(ctx: SdContext, opts: ReconcileRunOpts): Promise<ResultSet> {
  const { label } = opts;
  const head = readHeadDirect(ctx.repoRoot);
  const streams = readStreams(ctx.workspaceDir);
  const stream = currentStream(streams, ctx.wtName);
  const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
  const namedStreamBinding = stream !== DEFAULT_STREAM ? streams.streams[stream] : undefined;
  const namedStreamPullAuthorization = (() => {
    if (stream === DEFAULT_STREAM) {
      return null;
    }
    if (!namedStreamBinding?.remoteBranch) {
      return null;
    }
    const context = sidequest ? `sidequest ${sidequest.name ?? "<name>"}` : `stream ${stream}`;
    const boundRemote = namedStreamBinding.remote ?? "origin";
    const boundBranch = namedStreamBinding.remoteBranch;
    const targetBranch = namedStreamBinding.pr?.targetRef?.replace(/^refs\/heads\//, "");
    const selectedRemote = opts.remoteExplicit ? (opts.remote ?? "origin") : boundRemote;
    const targetRemoteSuffix = opts.remoteExplicit && selectedRemote !== boundRemote ? ` -r ${boundRemote}` : "";
    const guidance = targetBranch && targetBranch !== boundBranch
      ? `Use 'sd ${label}' for the bound branch, or 'sd ${label} ${targetBranch}${targetRemoteSuffix}' for the integration target.`
      : `Use 'sd ${label}' for the bound branch.`;

    if (opts.remoteExplicit && selectedRemote !== boundRemote) {
      const branch = opts.streamBranch ? ` ${opts.streamBranch}` : "";
      return new SodaError({
        sdMessage: `soda: sd ${label}${branch} via remote ${selectedRemote} is not authorized for ${context}; it is bound to remote ${boundRemote}.`,
        hint: guidance,
      });
    }

    const target = opts.streamBranch ?? boundBranch;
    if (!target || (target !== boundBranch && target !== targetBranch)) {
      return new SodaError({
        sdMessage: `soda: sd ${label} ${opts.streamBranch ?? "<bound branch>"} is not authorized for ${context}.`,
        hint: guidance,
      });
    }

    return {
      remote: selectedRemote,
      target,
      preserveBinding: true,
      recordedTarget: targetBranch !== undefined && target === targetBranch && target !== boundBranch,
    };
  })();
  if (namedStreamPullAuthorization instanceof SodaError) {
    throw namedStreamPullAuthorization;
  }
  if (sidequest && stream !== DEFAULT_STREAM && !opts.allowSidequestNamedStream && !namedStreamPullAuthorization) {
    throw new SodaError(remoteCommandBlockedInSidequest(sidequest, label));
  }

  // Fetch-only updates remote-tracking refs and reports how far behind the
  // local tip is, without recovery, merge-transaction handling, worktree
  // advance, stream mutation, or publish. It short-circuits before every path
  // that would move local state, so it is safe on the branch, a named stream,
  // and detached HEAD alike.
  if (opts.fetchOnly) {
    return runFetchOnly(ctx, opts, head, stream);
  }

  // On a named stream, HEAD is detached at the stream tip. Reconcile means
  // "rebase my stream onto the advanced base", not the branch fast-forward
  // path below. The default stream and any attached branch keep the original
  // behavior untouched.

  // Recover from an interrupted prior reconcile FIRST, on BOTH the branch and
  // stream paths, before any early return or fresh capture, so the carried edit
  // is never dropped or stranded. Preview (-n) must never mutate the worktree,
  // so it skips recovery.
  //   - A durable carry journal means a crash BEFORE the conflict record existed
  //     (ours lived only in memory): re-apply ours from the journal (case 1).
  //   - viewFlushed:false on a record means a crash AFTER the record but before
  //     the markers: re-materialize the view from the record (case 2).
  // After recovering, re-run auto-discovery so a restored edit that buildContext's
  // earlier pass pruned (it briefly looked clean at the rebased base) is re-opened
  // and the reconcile carries it forward.
  if (!opts.preview && head.ref) {
    if (await recoverCarryJournal(ctx)) {
      await autoDiscoverPending(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
    }
    healCarriedConflicts(ctx);
  }

  // A pending merge transaction is unfinished work: re-running reconcile would
  // overwrite its conflict records and rebuild the merge from new tips, blowing
  // away any partial resolutions. Refuse until the merge is finalized. Preview is
  // read-only, so it is allowed to report.
  if (!opts.preview && mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: `soda: a stream merge is in progress; finalize it before reconciling again.`,
      hint: "Resolve each file ('sd resolve <file> -a <ref>'), then 'sd submit'. 'sd conflicts' lists what remains.",
    });
  }

  if (!head.ref && stream !== DEFAULT_STREAM) {
    // A stream BOUND to a remote branch (or `sd pull <branch>` naming one)
    // integrates that branch into the stream rather than rebasing onto the
    // default base. An unbound stream with no branch arg keeps rebasing.
    if (opts.publish && namedStreamPullAuthorization && opts.preview) {
      return previewReconcile(
        ctx,
        opts,
        namedStreamPullAuthorization.target,
        namedStreamPullAuthorization.remote,
        `refs/sd/streams/${stream}`,
        stream,
      );
    }
    if (opts.publish && namedStreamPullAuthorization) {
      return reconcileBoundSidequestStream(
        ctx,
        opts,
        stream,
        namedStreamPullAuthorization.remote,
        namedStreamPullAuthorization.target,
      );
    }
    if (!opts.publish) {
      const binding = readStreams(ctx.workspaceDir).streams[stream];
      const target = opts.streamBranch ?? binding?.remoteBranch;
      if (target) {
        const remote = namedStreamPullAuthorization?.remote ?? opts.remote ?? "origin";
        const preserveBinding = namedStreamPullAuthorization?.preserveBinding ?? false;
        const recordedTarget = namedStreamPullAuthorization?.recordedTarget ?? false;
        return integrateStreamBranch(ctx, opts, stream, remote, target, preserveBinding, recordedTarget);
      }
    }
    return streamReconcile(ctx, opts, stream);
  }

  // A branch positional adopts/integrates a remote branch INTO a named stream;
  // it has no meaning on the default/attached branch. Reject rather than discard
  // the user's explicit input, mirroring `sd push <branch>`.
  if (opts.streamBranch) {
    throw new SodaError({
      sdMessage: `soda: 'sd ${label} <branch>' adopts a remote branch into a named stream; you are on the default stream.`,
      hint: `Bind a remote branch with 'sd stream bind origin/<branch>', then run 'sd ${label}'.`,
    });
  }

  if (!head.ref) {
    throw new SodaError({
      sdMessage: `soda: cannot ${label} on detached HEAD.`,
      hint: "Use 'sd stream switch default' to return to the default stream, or raw git to check out a branch.",
    });
  }
  const branch = head.ref.replace(/^refs\/heads\//, "");
  const { remote, target, usingBinding } = resolveDefaultStreamBinding(ctx, stream, opts, branch);

  // No remote to reconcile against: there is nothing to pull or publish, so
  // report the workspace as already current rather than erroring.
  if (!hasConfiguredOrigin(ctx, remote)) {
    return upToDate(label, branch, `${remote}/${target}`);
  }

  if (opts.preview) {
    return usingBinding
      ? previewDefaultStreamBinding(ctx, opts, branch, remote, target)
      : previewReconcile(ctx, opts, branch, remote);
  }

  if (usingBinding) {
    return reconcileDefaultStreamBinding(ctx, opts, branch, remote, target);
  }

  // Reconciling fast-forwards the working tree only when the branch is behind
  // or diverged. The engine calls this guard immediately before it would move
  // the working tree, so an ahead or up-to-date branch with opened files is
  // never blocked.
  const worktreeGuard = () => {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${label} with opened files. Run 'sd revert' first, or pass -f to force.`,
      });
    }
  };

  let result: ReconcileOutcome;
  try {
    result = await withLock(ctx.workspaceDir, async () => {
      ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
      const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
      if (fs.existsSync(idxPath)) {
        fs.rmSync(idxPath, { force: true });
      }
      return await reconcileBranch({
        repoRoot: ctx.repoRoot,
        branch,
        remote,
        fetch: true,
        scratchIndex: idxPath,
        publish: opts.publish,
        force: opts.force,
        commandLabel: label,
        worktreeGuard,
        onProgress: opts.onProgress,
      });
    });
  } catch (err) {
    if (err instanceof ReconcileError && err.code === "conflict" && err.ours && err.theirs) {
      return recordDefaultBranchDivergence(ctx, opts, branch, remote, target, err.ours, err.theirs);
    }
    throw mapReconcileError(err, label);
  }

  if (result.status === "fast-forward") {
    recordHookEntry(ctx, opts);
  }

  // Keep the drift detector aligned with the advanced branch ref so the next
  // sd invocation does not flag this reconcile as external drift.
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = result.newSha;
    s.lastReconcileAt = new Date().toISOString();
  });

  return buildResult(result, label, opts.publish, ctx.repoRoot, head.sha);
}

interface ReconcileDetailFields {
  reason?: string;
  current?: string | null;
  incoming?: string | null;
  mergeBase?: string | null;
  ahead?: number;
  behind?: number;
  transactionId?: string | null;
  publishPlan?: string;
  bindingRemote?: string;
  bindingRemoteBranch?: string;
  defaultBranchPresent?: boolean;
  unionedPaths?: string[];
  integratedPaths?: string[];
  conflictPaths?: string[];
}

function appendReconcileDetailFields(fields: ResultField[], detail?: ReconcileDetailFields): ResultField[] {
  if (!detail) {
    return fields;
  }
  const pushScalar = (tag: string, value: string | number | boolean | null | undefined): void => {
    if (value !== undefined) {
      fields.push({ tag, value });
    }
  };
  pushScalar("reason", detail.reason);
  pushScalar("current", detail.current);
  pushScalar("incoming", detail.incoming);
  pushScalar("mergeBase", detail.mergeBase);
  pushScalar("ahead", detail.ahead);
  pushScalar("behind", detail.behind);
  pushScalar("transactionId", detail.transactionId);
  pushScalar("publishPlan", detail.publishPlan);
  pushScalar("bindingRemote", detail.bindingRemote);
  pushScalar("bindingRemoteBranch", detail.bindingRemoteBranch);
  pushScalar("defaultBranchPresent", detail.defaultBranchPresent);
  for (const p of detail.unionedPaths ?? []) {
    fields.push({ tag: "unionPath", value: p });
  }
  for (const p of detail.integratedPaths ?? []) {
    fields.push({ tag: "integratedPath", value: p });
  }
  for (const p of detail.conflictPaths ?? []) {
    fields.push({ tag: "conflictPath", value: p });
  }
  return fields;
}

export interface RepairCommandOpts {
  publish: boolean;
  preview: boolean;
  label: string;
}

function repairReason(): string {
  return "default-stream-divergence";
}

function repairAction(
  ours: string,
  theirs: string | null,
  previousRemoteTip: string | null,
  repoRoot: string,
): "up-to-date" | "ahead" | "fast-forward" | "refuse" {
  if (!theirs) {
    return "refuse";
  }
  if (theirs === ours) {
    return "up-to-date";
  }
  if (isAncestor(theirs, ours, repoRoot)) {
    return "ahead";
  }
  if (isAncestor(ours, theirs, repoRoot)) {
    return "fast-forward";
  }
  if (previousRemoteTip && previousRemoteTip !== theirs && isAncestor(previousRemoteTip, ours, repoRoot)) {
    return "ahead";
  }
  if (previousRemoteTip && previousRemoteTip !== ours && isAncestor(ours, previousRemoteTip, repoRoot)) {
    return "fast-forward";
  }
  return "refuse";
}

function buildRepairRefusedResult(
  label: string,
  branch: string,
  remote: string,
  target: string,
  upstream: string,
  reason: string,
  text: string,
  detail?: ReconcileDetailFields,
): ResultSet {
  const rs = new ResultSet(label);
  const fields: ResultField[] = [
    { tag: "status", value: "refused" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false },
    { tag: "pushed", value: false },
  ];
  const detailWithoutReason = detail ? { ...detail, reason: undefined } : undefined;
  appendReconcileDetailFields(fields, detailWithoutReason);
  fields.push({ tag: "reason", value: reason });
  rs.addRecord(fields, text);
  return rs;
}

function repairBranchSafetyRefusal(
  label: string,
  head: ReturnType<typeof readHeadDirect>,
  binding: { remoteBranch?: string } | undefined,
  branch: string,
  remote: string,
  target: string,
  upstream: string,
): ResultSet | null {
  const expectedBranch = binding?.remoteBranch ?? branch;
  if (head.ref && head.ref.startsWith("refs/heads/")) {
    const actualBranch = head.ref.replace(/^refs\/heads\//, "");
    if (actualBranch !== expectedBranch) {
      return buildRepairRefusedResult(
        label,
        branch,
        remote,
        target,
        upstream,
        "branch-safety",
        `Refused to repair ${branch} because the default stream expects local branch ${expectedBranch}.`,
        {
          reason: "branch-safety",
          current: actualBranch,
          incoming: null,
          mergeBase: null,
          ahead: 0,
          behind: 0,
          publishPlan: `Local branch ${actualBranch} is not the expected repair branch ${expectedBranch}.`,
          bindingRemote: remote,
          bindingRemoteBranch: target,
        },
      );
    }
    return null;
  }
  if (!head.ref) {
    return buildRepairRefusedResult(
      label,
      branch,
      remote,
      target,
      upstream,
      "branch-safety",
      `Refused to repair ${branch} because the default stream expects local branch ${expectedBranch}.`,
      {
        reason: "branch-safety",
        current: "HEAD",
        incoming: null,
        mergeBase: null,
        ahead: 0,
        behind: 0,
        publishPlan: `Detached HEAD is not the expected repair branch ${expectedBranch}.`,
        bindingRemote: remote,
        bindingRemoteBranch: target,
      },
    );
  }
  return null;
}

export async function previewDefaultStreamRepair(ctx: SdContext, opts: RepairCommandOpts): Promise<ResultSet> {
  const head = readHeadDirect(ctx.repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "HEAD";
  const streams = readStreams(ctx.workspaceDir);
  const binding = streams.streams[DEFAULT_STREAM];
  const remote = binding?.remote ?? "origin";
  const target = binding?.remoteBranch ?? branch;
  const upstream = `${remote}/${target}`;
  const ours = head.sha;
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: local branch ${branch} has no commits.` });
  }
  const branchSafetyFailure = repairBranchSafetyRefusal(opts.label, head, binding, branch, remote, target, upstream);
  if (branchSafetyFailure) {
    return branchSafetyFailure;
  }
  const previousRemoteTip = revParse(`refs/remotes/${remote}/${target}`, ctx.repoRoot);
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    const rs = new ResultSet(opts.label);
    const fields: ResultField[] = [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "remote", value: remote },
      { tag: "branchTarget", value: target },
      { tag: "upstream", value: upstream },
      { tag: "worktreeUpdated", value: false },
      { tag: "published", value: false },
      { tag: "pushed", value: false },
    ];
    appendReconcileDetailFields(fields, {
      reason: repairReason(),
      current: ours,
      incoming: null,
      mergeBase: null,
      ahead: countCommits("HEAD", ctx.repoRoot),
      behind: 0,
      publishPlan: `${branch} has no remote repair target at ${upstream}.`,
      bindingRemote: remote,
      bindingRemoteBranch: target,
    });
    rs.addRecord(fields, `${branch} has no remote repair target at ${upstream}.`);
    return rs;
  }
  const theirs = fr.tip;
  const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  const action = repairAction(ours, theirs, previousRemoteTip, ctx.repoRoot);
  const rs = new ResultSet(opts.label);
  const fields: ResultField[] = [
    { tag: "status", value: "preview" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false },
    { tag: "pushed", value: false },
  ];
  appendReconcileDetailFields(fields, {
    reason: repairReason(),
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    integratedPaths: detail.theirsOnlyPaths,
    conflictPaths: detail.conflictPaths,
  });
  rs.addRecord(fields, previewDefaultStreamBindingText(branch, upstream, action, {
    reason: repairReason(),
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    integratedPaths: detail.theirsOnlyPaths,
    conflictPaths: detail.conflictPaths,
  }));
  return rs;
}

export async function executeDefaultStreamRepair(ctx: SdContext, opts: RepairCommandOpts): Promise<ResultSet> {
  const head = readHeadDirect(ctx.repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "HEAD";
  const streams = readStreams(ctx.workspaceDir);
  const binding = streams.streams[DEFAULT_STREAM];
  const remote = binding?.remote ?? "origin";
  const target = binding?.remoteBranch ?? branch;
  const upstream = `${remote}/${target}`;
  const ours = head.sha;
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: local branch ${branch} has no commits.` });
  }
  const branchSafetyFailure = repairBranchSafetyRefusal(opts.label, head, binding, branch, remote, target, upstream);
  if (branchSafetyFailure) {
    return branchSafetyFailure;
  }
  const previousRemoteTip = revParse(`refs/remotes/${remote}/${target}`, ctx.repoRoot);
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    return buildRepairRefusedResult(
      opts.label,
      branch,
      remote,
      target,
      upstream,
      repairReason(),
      `${branch} has no remote repair target at ${upstream}.`,
      {
        reason: repairReason(),
        current: ours,
        incoming: null,
        mergeBase: null,
        ahead: countCommits("HEAD", ctx.repoRoot),
        behind: 0,
        publishPlan: `${branch} has no remote repair target at ${upstream}.`,
        bindingRemote: remote,
        bindingRemoteBranch: target,
      },
    );
  }
  const theirs = fr.tip;
  const status = pal.index.statusPorcelain(ctx.repoRoot).stdout.trim();
  if (status.length > 0) {
    const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
    return buildRepairRefusedResult(
      opts.label,
      branch,
      remote,
      target,
      upstream,
      repairReason(),
      `Refused to repair ${branch} because the worktree has local changes.`,
      {
        reason: repairReason(),
        current: detail.current,
        incoming: detail.incoming,
        mergeBase: detail.mergeBase,
        ahead: detail.ahead,
        behind: detail.behind,
        publishPlan: bindingPublishPlan(opts, "refuse", branch, upstream),
        bindingRemote: remote,
        bindingRemoteBranch: target,
        unionedPaths: detail.unionedPaths,
        conflictPaths: detail.conflictPaths,
      },
    );
  }
  const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  const action = repairAction(ours, theirs, previousRemoteTip, ctx.repoRoot);
  if (action === "refuse") {
    return recordDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, {
      reason: repairReason(),
      current: detail.current,
      incoming: detail.incoming,
      mergeBase: detail.mergeBase,
      ahead: detail.ahead,
      behind: detail.behind,
      bindingRemote: remote,
      bindingRemoteBranch: target,
      unionedPaths: detail.unionedPaths,
      conflictPaths: detail.conflictPaths,
    }, opts.publish ? "sync-step" : "pull");
  }
  const published = opts.publish && action === "ahead"
    ? await publishDefaultStreamBinding(ctx, remote, target, ours)
    : false;
  if (action === "fast-forward") {
    const ff = await fastForwardHealingPhantoms(theirs, ctx.repoRoot);
    if (ff.status !== 0) {
      throw new SodaError({
        sdMessage: `soda: sd ${opts.label}: cannot fast-forward ${branch} to ${upstream}: ${ff.stderr.trim()}`,
      });
    }
    recordHookEntry(ctx, opts);
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    updateStreamPrBinding(st, target, s.defaultBranch, action === "fast-forward" ? theirs : ours);
    s.streams[DEFAULT_STREAM] = st;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = action === "fast-forward" ? theirs : ours;
    s.lastReconcileAt = new Date().toISOString();
  });
  return defaultStreamBindingRecord(
    ctx,
    opts.label,
    branch,
    remote,
    target,
    action === "fast-forward" ? theirs : ours,
    action,
    action === "fast-forward",
    published,
    action === "fast-forward"
      ? `Integrated ${upstream} into ${branch} at ${theirs}.`
      : action === "ahead"
        ? `local branch ${branch} is ahead of ${upstream}`
        : `${branch} is up to date with ${upstream}`,
    {
      reason: repairReason(),
      current: detail.current,
      incoming: detail.incoming,
      mergeBase: detail.mergeBase,
      ahead: detail.ahead,
      behind: detail.behind,
      bindingRemote: remote,
      bindingRemoteBranch: target,
      unionedPaths: detail.unionedPaths,
      conflictPaths: detail.conflictPaths,
    },
    [{ tag: "pushed", value: published }],
  );
}

function bindingPublishPlan(
  opts: { publish: boolean },
  action: "up-to-date" | "ahead" | "fast-forward" | "refuse",
  branch: string,
  upstream: string,
): string {
  switch (action) {
    case "up-to-date":
      return `${branch} already matches ${upstream}; no repair or publish is needed.`;
    case "ahead":
      return opts.publish
        ? `Would publish the current local tip of ${branch} to ${upstream} without a repair transaction.`
        : `${branch} is already ahead of ${upstream}; no publish would occur.`;
    case "fast-forward":
      return opts.publish
        ? `Would fast-forward ${branch} to ${upstream}; publish is a no-op because the remote already has the incoming tip.`
        : `Would fast-forward ${branch} to ${upstream} locally.`;
    case "refuse":
      return opts.publish
        ? `Would record a durable repair transaction. After resolve and verification, 'sd continue' would finalize and publish the repair to ${upstream}.`
        : `Would record a durable repair transaction. After resolve and verification, run 'sd continue' to finalize the repair locally.`;
  }
}

function previewDefaultStreamBindingText(
  branch: string,
  upstream: string,
  action: "up-to-date" | "ahead" | "fast-forward" | "refuse",
  detail: ReconcileDetailFields,
): string {
  if (action === "up-to-date") {
    return `${branch} is up to date with ${upstream}.`;
  }
  if (action === "ahead") {
    return `${branch} is ahead of ${upstream}.`;
  }
  if (action === "fast-forward") {
    return `Would fast-forward ${branch} to ${upstream}.`;
  }
  const parts: string[] = [];
  if ((detail.unionedPaths?.length ?? 0) > 0) {
    parts.push(`${detail.unionedPaths!.length} path(s) would union`);
  }
  if ((detail.conflictPaths?.length ?? 0) > 0) {
    parts.push(`${detail.conflictPaths!.length} path(s) would conflict`);
  }
  const middle = parts.length > 0 ? `; ${parts.join('; ')}` : "";
  return `Would record a repair transaction for ${branch} against ${upstream} because the local branch and remote branch have diverged${middle}.`;
}

function previewDefaultStreamBinding(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  branch: string,
  remote: string,
  target: string,
): ResultSet {
  const upstream = `${remote}/${target}`;
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: sd ${opts.label}: local branch ${branch} has no commits.` });
  }

  if (fr.kind === "missing" || fr.tip === null) {
    const ahead = countCommits("HEAD", ctx.repoRoot);
    const rs = new ResultSet(opts.label);
    const fields: ResultField[] = [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "remote", value: remote },
      { tag: "branchTarget", value: target },
      { tag: "upstream", value: upstream },
      { tag: "worktreeUpdated", value: false },
      { tag: "published", value: false },
    ];
    appendReconcileDetailFields(fields, {
      current: ours,
      incoming: null,
      mergeBase: null,
      ahead,
      behind: 0,
      publishPlan: missingUpstreamText(opts, branch, upstream, ahead),
      bindingRemote: remote,
      bindingRemoteBranch: target,
    });
    rs.addRecord(fields, missingUpstreamText(opts, branch, upstream, ahead));
    return rs;
  }

  const theirs = fr.tip;
  if (!theirs) {
    return upToDate(opts.label, branch, upstream);
  }
  const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  const action =
    theirs === ours ? "up-to-date" : isAncestor(theirs, ours, ctx.repoRoot) ? "ahead" : isAncestor(ours, theirs, ctx.repoRoot) ? "fast-forward" : "refuse";
  const rs = new ResultSet(opts.label);
  const fields: ResultField[] = [
    { tag: "status", value: "preview" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false },
  ];
  type ReconcileDetailValueContract = {
    reason?: string;
    current: typeof detail.current;
    incoming: typeof detail.incoming;
    mergeBase: typeof detail.mergeBase;
    ahead: typeof detail.ahead;
    behind: typeof detail.behind;
    publishPlan: ReturnType<typeof bindingPublishPlan>;
    bindingRemote: string;
    bindingRemoteBranch: string;
    unionedPaths: typeof detail.unionedPaths;
    conflictPaths: typeof detail.conflictPaths;
  };
const reconcileDetail: ReconcileDetailValueContract = {
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    conflictPaths: detail.conflictPaths,
  };
  if (action === "refuse") {
    reconcileDetail.reason = "default stream and remote branch have diverged";
  }
  appendReconcileDetailFields(fields, reconcileDetail);
  rs.addRecord(fields, previewDefaultStreamBindingText(branch, upstream, action, {
    reason: action === "refuse" ? "default stream and remote branch have diverged" : undefined,
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    conflictPaths: detail.conflictPaths,
  }));
  return rs;
}

type ResolveDefaultStreamBindingResultContract = { remote: string; target: string; usingBinding: boolean };
function resolveDefaultStreamBinding(
  ctx: SdContext,
  stream: string,
  opts: ReconcileRunOpts,
  branch: string,
): ResolveDefaultStreamBindingResultContract {
  const binding = stream === DEFAULT_STREAM ? readStreams(ctx.workspaceDir).streams[DEFAULT_STREAM] : undefined;
  const target = stream === DEFAULT_STREAM && binding?.remoteBranch ? binding.remoteBranch : branch;
  const remote = !opts.remoteExplicit && binding?.remote ? binding.remote : (opts.remote ?? "origin");
  return { remote, target, usingBinding: stream === DEFAULT_STREAM && binding?.remoteBranch !== undefined };
}

async function reconcileDefaultStreamBinding(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  branch: string,
  remote: string,
  target: string,
): Promise<ResultSet> {
  const upstream = `${remote}/${target}`;
  const label = opts.label;
  // Bound-default sync/pull must announce remote work the same way reconcileBranch does.
  // Without these events the progress renderer stays silent for the whole fetch/push.
  const emit = (
    phase: ProgressEvent["phase"],
    message: string,
    details: Pick<ProgressEvent, "fraction" | "current" | "total" | "attempt"> = {},
  ): void => {
    opts.onProgress?.({ command: label, phase, message, ...details });
  };
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: local branch ${branch} has no commits.` });
  }

  emit("fetch", `fetching ${upstream}`);
  const fr = await fetchUpstreamAsync(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      s.streams[DEFAULT_STREAM] = st;
    });
    return upToDate(opts.label, branch, upstream);
  }

  emit("classify", `comparing local branch with ${upstream}`);
  const theirs = fr.tip;
  // Ancestry first. Full path inspect loads blob content for dual-changed files
  // and must not run for ahead / fast-forward / up-to-date.
  const action =
    theirs === ours ? "up-to-date" : isAncestor(theirs, ours, ctx.repoRoot) ? "ahead" : isAncestor(ours, theirs, ctx.repoRoot) ? "fast-forward" : "refuse";
  const streams = readStreams(ctx.workspaceDir);
  const bindingBase = {
    bindingRemote: remote,
    bindingRemoteBranch: target,
    defaultBranchPresent: Object.prototype.hasOwnProperty.call(streams, "defaultBranch"),
  } as const;

  if (action === "refuse") {
    const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
    return recordDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, {
      reason: "default-stream-binding-diverged",
      ...bindingBase,
      current: detail.current,
      incoming: detail.incoming,
      mergeBase: detail.mergeBase,
      ahead: detail.ahead,
      behind: detail.behind,
      unionedPaths: detail.unionedPaths,
      integratedPaths: detail.theirsOnlyPaths,
      conflictPaths: detail.conflictPaths,
    });
  }

  const bindingDetail = {
    current: ours,
    incoming: theirs,
    mergeBase: /* SAFETY: asserted as string | null. */ null as string | null,
    ahead: revListCount(theirs, ours, ctx.repoRoot),
    behind: revListCount(ours, theirs, ctx.repoRoot),
    ...bindingBase,
    unionedPaths: /* SAFETY: asserted as string[]. */ [] as string[],
    integratedPaths: /* SAFETY: asserted as string[]. */ [] as string[],
    conflictPaths: /* SAFETY: asserted as string[]. */ [] as string[],
  } satisfies ReconcileDetailFields;

  if (action === "ahead") {
    const published = opts.publish
      ? await publishDefaultStreamBinding(ctx, remote, target, ours, emit)
      : false;
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, ours);
      s.streams[DEFAULT_STREAM] = st;
    });
    return defaultStreamBindingRecord(
      ctx,
      opts.label,
      branch,
      remote,
      target,
      ours,
      published ? "already-ahead" : action,
      false,
      published,
      published ? `Published ${branch} to ${upstream} at ${ours}.` : `local branch ${branch} is ahead of ${upstream}`,
      bindingDetail,
    );
  }

  if (action === "up-to-date") {
    if (opts.publish) {
      await publishDefaultStreamBinding(ctx, remote, target, ours, emit);
    }
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, ours);
      s.streams[DEFAULT_STREAM] = st;
    });
    return defaultStreamBindingRecord(
      ctx,
      opts.label,
      branch,
      remote,
      target,
      ours,
      action,
      false,
      opts.publish,
      `${branch} is up to date with ${upstream}`,
      bindingDetail,
    );
  }

  if (countOpened(ctx) > 0 && !opts.force) {
    throw new SodaError({
      sdMessage: `soda: cannot ${opts.label} with opened files. Run 'sd revert' first, or pass -f to force.`,
    });
  }

  const ff = opts.force
    ? await pal.worktree.resetHardAsync(theirs, ctx.repoRoot)
    : await fastForwardHealingPhantoms(theirs, ctx.repoRoot);
  if (ff.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: cannot fast-forward ${branch} to ${upstream}: ${ff.stderr.trim()}`,
    });
  }
  recordHookEntry(ctx, opts);

  const published = opts.publish
    ? await publishDefaultStreamBinding(ctx, remote, target, theirs, emit)
    : false;
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    updateStreamPrBinding(st, target, s.defaultBranch, theirs);
    s.streams[DEFAULT_STREAM] = st;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastKnownHEAD = theirs;
    st.lastReconcileAt = new Date().toISOString();
  });
  return defaultStreamBindingRecord(
    ctx,
    opts.label,
    branch,
    remote,
    target,
    theirs,
    "fast-forward",
    true,
    published,
    `Integrated ${upstream} into ${branch} at ${theirs}.`,
    bindingDetail,
  );
}

async function publishDefaultStreamBinding(
  ctx: SdContext,
  remote: string,
  target: string,
  ours: string,
  emit?: (phase: ProgressEvent["phase"], message: string) => void,
): Promise<boolean> {
  emit?.("push", `publishing to ${remote}/${target}`);
  const pr = await pushFfAsync(remote, ours, target, ctx.repoRoot);
  if (pr.kind === "retry") {
    throw new SodaError({
      sdMessage: `soda: push to ${remote}/${target} was rejected: the remote advanced.`,
      hint: "Run sd pull (to keep your commits) or sd sync (to reconcile and publish) first.",
    });
  }
  if (pr.kind !== "ok") {
    throw new SodaError({ sdMessage: pushFailedMessage("push", remote, target, pr.stderr) });
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    st.lastPushedTip = ours;
    updateStreamPrBinding(st, target, s.defaultBranch, ours);
    s.streams[DEFAULT_STREAM] = st;
  });
  return true;
}

function defaultStreamBindingRecord(
  ctx: SdContext,
  label: string,
  branch: string,
  remote: string,
  target: string,
  tip: string,
  action: string,
  worktreeUpdated: boolean,
  published: boolean,
  text: string,
  detail?: ReconcileDetailFields,
  extraFields: ResultField[] = [],
): ResultSet {
  const rs = new ResultSet(label);
  const fields: ResultField[] = [
    { tag: "status", value: action },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: `${remote}/${target}` },
    { tag: "tip", value: tip },
    { tag: "worktreeUpdated", value: worktreeUpdated },
    { tag: "published", value: published },
    ...(label === "pull" && worktreeUpdated && detail?.behind !== undefined
      ? [{ tag: "pulled", value: detail.behind }]
      : []),
    ...(label === "sync" && detail?.behind !== undefined
      ? [
        { tag: "pulled", value: worktreeUpdated ? detail.behind : 0 },
        { tag: "pushed", value: published
          ? (detail.incoming ? revListCount(detail.incoming, tip, ctx.repoRoot) : countCommits(tip, ctx.repoRoot))
          : 0 },
      ]
      : []),
    ...extraFields,
  ];
  appendReconcileDetailFields(fields, detail);
  const eventId = ctx.globals.journalEventId;
  if (eventId) {
    fields.push({ tag: "eventId", value: eventId });
  }
  rs.addRecord(fields, text);
  return rs;
}

function normalizeRepoPath(value: string): string {
  return path.posix.normalize(value.replace(/\\/g, "/"));
}

export function foldFootprint(repoRoot: string, base: string, ours: string, theirs: string): Set<string> {
  const paths = new Set<string>();
  const addDiff = (left: string, right: string) => {
    const diff = pal.diff.nameStatusZBetween(left, right, repoRoot);
    if (diff.status !== 0) {
      throw new Error(`fold footprint diff ${left}..${right} failed: ${diff.stderr.trim()}`);
    }
    const parts = diff.stdout.split("\0");
    for (let i = 0; i < parts.length - 1; i += 2) {
      const rel = parts[i + 1];
      if (rel) {
        paths.add(normalizeRepoPath(rel));
      }
    }
  };
  addDiff(base, ours);
  addDiff(base, theirs);
  return paths;
}

function countOpened(ctx: SdContext): number {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  return Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
}

function countOpenedInAffectedPaths(ctx: SdContext, affectedPaths: Set<string>): number {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  let count = 0;
  for (const ch of Object.values(pending.changelists)) {
    for (const file of ch.files) {
      const rel = normalizeRepoPath(path.relative(ctx.repoRoot, file.workspacePath));
      if (affectedPaths.has(rel)) {
        count += 1;
      }
    }
  }
  return count;
}

async function reconcileBoundSidequestStream(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  stream: string,
  remote: string,
  target: string,
): Promise<ResultSet> {
  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one.",
    });
  }

  const streamRef = `refs/sd/streams/${stream}`;
  const streamTip = revParse(streamRef, ctx.repoRoot);
  const headTip = revParse("HEAD", ctx.repoRoot);
  if (!streamTip || !headTip) {
    throw new SodaError({ sdMessage: `soda: stream ${stream} has no commits.` });
  }
  if (streamTip !== headTip) {
    throw new SodaError({
      sdMessage: `soda: sidequest worktree HEAD does not match stream ${stream}.`,
      hint: "Run 'sd status' to inspect the sidequest before syncing.",
    });
  }

  const worktreeGuard = () => {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${opts.label} stream ${stream} with opened files.`,
        hint: "Run 'sd revert' first, or pass -f to force.",
      });
    }
  };

  let result: ReconcileOutcome;
  try {
    result = await withLock(ctx.workspaceDir, async () => {
      ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
      const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
      if (fs.existsSync(idxPath)) {
        fs.rmSync(idxPath, { force: true });
      }
      return reconcileBranch({
        repoRoot: ctx.repoRoot,
        branch: target,
        remote,
        localRef: streamRef,
        advanceLocal: async (nextSha, previousSha) => {
          const ff = opts.force
            ? await pal.worktree.resetHardAsync(nextSha, ctx.repoRoot)
            : await fastForwardHealingPhantoms(nextSha, ctx.repoRoot);
          if (ff.status !== 0) {
            throw new ReconcileError(
              "worktree-blocked",
              `sd ${opts.label}: cannot update stream ${stream}: ${ff.stderr.trim()}`,
            );
          }
          updateRefCas(streamRef, nextSha, previousSha, ctx.repoRoot);
        },
        fetch: true,
        scratchIndex: idxPath,
        publish: true,
        force: opts.force,
        commandLabel: opts.label,
        worktreeGuard,
        onProgress: opts.onProgress,
      });
    });
  } catch (err) {
    if (err instanceof ReconcileError && err.code === "conflict" && err.ours && err.theirs) {
      return recordBranchDivergence(ctx, opts, stream, target, remote, err.ours, err.theirs, true);
    }
    throw mapReconcileError(err, opts.label);
  }

  if (result.worktreeUpdated) {
    recordHookEntry(ctx, opts);
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[stream];
    if (!st) {
      throw new Error(`internal: missing stream ${stream} after bound sync`);
    }
    st.tip = result.newSha;
    st.remote = remote;
    st.remoteBranch = target;
    st.lastPushedTip = result.newSha;
    if (st.pr) {
      st.pr.sourceRef = reviewRef(target);
      st.pr.lastSeenRemoteTip = result.newSha;
      st.pr.updatedAt = new Date().toISOString();
    }
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastKnownHEAD = result.newSha;
    st.lastReconcileAt = new Date().toISOString();
  });

  return buildResult(result, opts.label, true, ctx.repoRoot, streamTip, stream);
}

/**
 * `sd pull [<branch>]` on a stream bound to a remote branch: integrate that
 * branch into the stream. Reuses the inbound half of the reconcile contract but
 * against the BOUND branch (not the default base): fast-forward the stream to the
 * remote tip when it advanced, report up-to-date / ahead otherwise, and on a true
 * divergence record a union merge of the two tips (stream as ours, the remote
 * branch as theirs) as a pending `MergeTransaction` so a later `sd submit`
 * finalizes the correct 2-parent commit, rather than refusing. `<branch>`
 * adopts/retargets by recording the binding.
 */
async function integrateStreamBranch(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  stream: string,
  remote: string,
  target: string,
  preserveBinding = false,
  recordedTarget = false,
): Promise<ResultSet> {
  const upstream = `${remote}/${target}`;
  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one.",
    });
  }

  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: stream ${stream} has no commits.` });
  }

  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    // Adopting a branch that does not exist remotely is a user error; a bare
    // pull against a vanished branch simply has nothing to integrate.
    if (opts.streamBranch) {
      const pushFlag = remote === "origin" ? "" : `-r ${remote} `;
      throw new SodaError({
        sdMessage: `soda: ${upstream} does not exist.`,
        hint: `Publish it first with 'sd push ${pushFlag}${target}', or name an existing branch.`,
      });
    }
    return streamIntegrateRecord(opts.label, stream, target, remote, ours, "up-to-date", false);
  }
  const theirs = fr.tip;

  // Classify against the bound branch tip.
  let action: "up-to-date" | "ahead" | "fast-forward" | "refuse";
  if (theirs === ours) {
    action = "up-to-date";
  } else if (isAncestor(theirs, ours, ctx.repoRoot)) {
    action = "ahead";
  } else if (isAncestor(ours, theirs, ctx.repoRoot)) {
    action = "fast-forward";
  } else {
    action = "refuse";
  }

  if (opts.preview) {
    return streamIntegrateRecord(
      opts.label,
      stream,
      target,
      remote,
      theirs,
      action,
      false,
      recordedTarget && action === "fast-forward",
    );
  }

  if (action === "refuse") {
    // True divergence: record the merge of the two tips instead of refusing.
    // Conflicts become structured records, the merge becomes a durable
    // transaction, and submit later finalizes the correct 2-parent commit.
    return recordBranchDivergence(ctx, opts, stream, target, remote, ours, theirs, preserveBinding, recordedTarget);
  }

  // Only the fast-forward path moves the worktree. Refuse to strand opened files
  // unless forced, mirroring the stream-switch guard.
  let worktreeUpdated = false;
  if (action === "fast-forward") {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${opts.label} stream ${stream} with opened files.`,
        hint: "Run 'sd revert' first, or pass -f to force.",
      });
    }
    const ff = opts.force
      ? await pal.worktree.resetHardAsync(theirs, ctx.repoRoot)
      : await fastForwardHealingPhantoms(theirs, ctx.repoRoot);
    if (ff.status !== 0) {
      throw new SodaError({
        sdMessage: `soda: sd ${opts.label}: cannot fast-forward stream ${stream} to ${upstream}: ${ff.stderr.trim()}`,
      });
    }
    recordHookEntry(ctx, opts);
    pal.refs.updateRef(`refs/sd/streams/${stream}`, theirs, ctx.repoRoot);
    worktreeUpdated = true;
  }

  if (preserveBinding) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream];
      if (st) {
        if (action === "fast-forward") {
          st.tip = theirs;
        }
        if (!recordedTarget && st.pr) {
          st.pr.lastSeenRemoteTip = theirs;
          st.pr.updatedAt = new Date().toISOString();
        }
      }
    });
  } else {
    // Bind/retarget. Do NOT touch lastPushedTip here: that anchor authorizes a
    // later --force-with-lease and must mean "the tip WE published", never a tip we
    // merely pulled. After a fast-forward the stream tip already descends the remote
    // tip, so a later push is a clean fast-forward without the lease.
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream] ?? { name: stream, createdAt: new Date().toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, theirs);
      if (action === "fast-forward") {
        st.tip = theirs;
      }
      s.streams[stream] = st;
    });
  }
  if (worktreeUpdated) {
    await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
      st.lastKnownHEAD = theirs;
      st.lastReconcileAt = new Date().toISOString();
    });
  }

  return streamIntegrateRecord(
    opts.label,
    stream,
    target,
    remote,
    theirs,
    action,
    worktreeUpdated,
    recordedTarget && action === "fast-forward",
    action === "fast-forward" ? revListCount(ours, theirs, ctx.repoRoot) : 0,
  );
}

/**
 * Record a true stream<->remote-branch divergence as a pending merge instead of
 * refusing. The two tips are merged with the shared engine: clean paths land in
 * the worktree, real overlaps become structured conflict records, and the whole
 * merge becomes a durable `MergeTransaction` so a later `sd submit` finalizes the
 * correct 2-parent commit (never a 1-parent commit that drops the merged parent).
 *
 * The record/marker ordering mirrors the carry path: write the conflict records
 * and the transaction first, flush the worktree markers second, flip viewFlushed
 * third, all under the WORKSPACE lock. A crash between the record and the markers
 * leaves records with no markers, which submit already refuses.
 */
/** Parameters for the shared merge recorder: the two tips, their identity refs,
 *  the ref finalize advances, and an optional remote anchor (#2 only). */
export interface RecordMergeParams {
  ours: string;
  theirs: string;
  origin: ConflictOrigin;
  currentRef: SideRef;
  otherRef: SideRef;
  targetRef: string;
  remote?: { name: string; branch: string; observedTip: string };
  sidequest?: { name: string; stream: string };
  /** Command label for the opened-files guard message ("pull", "merge"). */
  label: string;
  force: boolean;
  affectedPaths?: Set<string>;
}

/**
 * Record a two-tip merge as a pending transaction, shared by #2 (stream<->remote
 * branch divergence) and #1 (`sd merge <stream>`). Clean paths land in the
 * worktree, real overlaps become structured conflict records, and the whole merge
 * becomes a durable `MergeTransaction` so a later `sd submit` finalizes the
 * correct 2-parent commit (never a 1-parent commit that drops the merged parent).
 *
 * The record/marker ordering is the crash-atomicity guarantee: write the conflict
 * records and the transaction first, flush the worktree (clean writes then
 * markers, each with its file mode) second, flip viewFlushed third, all under the
 * WORKSPACE lock. A crash between the record and the markers leaves records with
 * no markers, which submit already refuses.
 */
export async function recordMerge(
  ctx: SdContext,
  p: RecordMergeParams,
): Promise<{ base: string; conflicts: CarryConflict[] }> {
  const normalizedAffectedPaths = p.affectedPaths ? new Set([...p.affectedPaths].map(normalizeRepoPath)) : undefined;
  const openedCount = normalizedAffectedPaths
    ? countOpenedInAffectedPaths(ctx, normalizedAffectedPaths)
    : countOpened(ctx);
  // The merge writes the worktree, so refuse to clobber opened files unless forced.
  if (openedCount > 0 && !p.force) {
    throw new SodaError({
      sdMessage: `soda: cannot ${p.label} into a merge with opened files.`,
      hint: "Run 'sd revert' first, or pass -f to force.",
    });
  }

  const base = mergeBaseOf(ctx.repoRoot, p.ours, p.theirs);
  if (!base) {
    throw new SodaError({
      sdMessage: `soda: ${p.currentRef.name} and ${p.otherRef.name} have no common ancestor.`,
      hint: "These histories are unrelated; soda cannot merge them.",
    });
  }

  ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
  const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);

  const conflicts = await withLock(ctx.workspaceDir, async (): Promise<CarryConflict[]> => {
    const merge = await mergeCommits(ctx.repoRoot, { base, ours: p.ours, theirs: p.theirs }, scratchIndex);

    if (normalizedAffectedPaths) {
      const writePaths = new Set<string>();
      for (const w of merge.cleanWrites) {
        writePaths.add(normalizeRepoPath(w.path));
      }
      for (const conflict of merge.conflicts) {
        writePaths.add(normalizeRepoPath(conflict.path));
      }
      for (const writePath of writePaths) {
        if (!normalizedAffectedPaths.has(writePath)) {
          throw new Error(`internal: recordMerge wrote outside affectedPaths (${writePath})`);
        }
      }
    }

    const now = new Date().toISOString();

    // rerere: split the overlapping paths into those a cached resolution
    // pre-resolves and those that still need the user. The cache is
    // content-addressed by tripleHash, so an identical triple resolved on ANY
    // prior merge auto-applies here. Read the cache once under the lock, then hit
    // the in-memory map per path.
    const cache = readResolutionCache(ctx.workspaceDir);
    const cachedWrites: CleanWrite[] = [];
    // Edits that bake each auto-applied resolution into the durable merged tree
    // (a write blob or a removal), so finalize never depends on the worktree
    // flush for a cache-hit path: it has the SAME durability as a clean path.
    const cacheTreeEdits: Array<{ path: string; entry: null } | { path: string; mode: string; bytes: Buffer }> = [];
    // A still-conflicted path plus the bytes to materialize and any chunks the
    // per-chunk rerere cache already pre-decided. `markerBytes` is the partial
    // render (cached chunks resolved, the rest markered); `decisions` seed the
    // durable record so a later resolve / finalize treats those chunks as decided.
    const unresolved: Array<{ c: MergeConflictRecord; decisions?: Record<string, ChunkDecision>; markerBytes: Buffer }> = [];
    const chunkLabels = { ours: p.currentRef?.ref, theirs: p.otherRef?.ref };
    for (const c of merge.conflicts) {
      const hit = lookupInCache(cache, c.tripleHash);
      if (hit) {
        const bytes = hit.resolution === null ? null : Buffer.from(hit.resolution, "base64");
        cachedWrites.push({ path: c.path, bytes, mode: hit.mode });
        if (bytes === null) {
          cacheTreeEdits.push({ path: c.path, entry: null });
        } else {
          cacheTreeEdits.push({ path: c.path, mode: hit.mode ?? "100644", bytes });
        }
        continue;
      }
      // Whole-file cache miss: try the per-chunk rerere cache. A `full` pre-resolve
      // (every chunk cached) is baked into the tree exactly like a whole-file hit;
      // a `partial` keeps the conflict but pre-decides the cached chunks.
      const pre = preResolveChunks(ctx.repoRoot, cache, c, chunkLabels);
      if (pre.kind === "full") {
        const mode = c.oursMode ?? c.theirsMode ?? "100644";
        cachedWrites.push({ path: c.path, bytes: pre.bytes, mode });
        cacheTreeEdits.push({ path: c.path, mode, bytes: pre.bytes });
      } else if (pre.kind === "partial") {
        unresolved.push({ c, decisions: pre.decisions, markerBytes: pre.markerBytes });
      } else {
        unresolved.push({ c, markerBytes: c.markerBytes });
      }
    }

    // Bake the auto-applied resolutions into the merged tree. After this, a
    // cache-hit path is part of partialTree (durable) and is NOT a conflictPath,
    // so a crash before its worktree flush can never finalize stale bytes.
    const partialTree =
      cacheTreeEdits.length > 0 ? buildTree(ctx.repoRoot, merge.tree, cacheTreeEdits, scratchIndex) : merge.tree;

    const records: CarryConflict[] = unresolved.map(({ c, decisions, markerBytes }) => {
      const record: CarryConflict = {
        path: c.path,
        cls: ["default"],
        base: c.base,
        ours: c.ours,
        theirs: c.theirs,
        baseMode: c.baseMode,
        oursMode: c.oursMode,
        theirsMode: c.theirsMode,
        materialized: markerBytes.toString("base64"),
        viewFlushed: false,
        createdAt: now,
        origin: p.origin,
        currentRef: p.currentRef,
        otherRef: p.otherRef,
        tripleHash: c.tripleHash,
      };
      if (decisions) {
        record.decisions = decisions;
      }
      return record;
    });

    // A record carrying per-chunk `decisions` (a chunk-rerere partial pre-resolve)
    // is a v3 shape, so the store must be stamped v3 to stay fail-loud: an older
    // soda that speaks only v2 then REFUSES it instead of silently dropping the
    // pre-resolved chunk decisions. A decision-free store stays v2.
    const conflictsVersion = records.some((r) => r.decisions) ? 3 : 2;

    // Records + transaction BEFORE the markers, under the held WORKSPACE lock.
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: conflictsVersion, conflicts: records });
    const txn: MergeTransaction = {
      version: 2,
      id: crypto.randomUUID(),
      origin: p.origin,
      currentCommit: p.ours,
      incomingCommit: p.theirs,
      base,
      partialTree,
      // Only the still-unresolved paths need a finalize overlay from the worktree;
      // cache-hit paths are already baked into partialTree above.
      conflictPaths: unresolved.map((u) => u.c.path),
      targetRef: p.targetRef,
      remote: p.remote,
      sidequest: p.sidequest,
      createdAt: now,
    };
    writeMergeTransactionDirect(ctx.workspaceDir, ctx.wtName, txn);

    // Flush the clean merged paths into the worktree (it sits at `ours`), then the
    // conflict markers, then flip viewFlushed. Each write carries its file mode so
    // an exec bit survives the merge.
    const deletedPaths = new Set<string>();
    for (const w of merge.cleanWrites) {
      const abs = path.join(ctx.repoRoot, w.path);
      if (w.bytes === null) {
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
          deletedPaths.add(w.path.split("\\").join("/"));
        }
      } else {
        writeWorktreeFiltered(ctx.repoRoot, w.path, { bytes: w.bytes });
        applyFileMode(abs, w.mode);
      }
    }
    // Sync the auto-applied cache-hit paths into the worktree too. The resolution
    // is already durable in partialTree, so this write is a best-effort working-copy
    // sync, not the source of truth for finalize.
    for (const w of cachedWrites) {
      const abs = path.join(ctx.repoRoot, w.path);
      if (w.bytes === null) {
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
          deletedPaths.add(w.path.split("\\").join("/"));
        }
      } else {
        writeWorktreeFiltered(ctx.repoRoot, w.path, { bytes: w.bytes });
        applyFileMode(abs, w.mode);
      }
    }
    pruneEmptyDirs(ctx.repoRoot, [...deletedPaths]);
    await awaitConflictBarrier(ctx.workspaceDir);
    for (const u of unresolved) {
      const abs = path.join(ctx.repoRoot, u.c.path);
      fs.mkdirSync(path.dirname(abs), { recursive: true });
      fs.writeFileSync(abs, u.markerBytes);
      // The markered file takes the current side's mode by default; resolving by
      // ref later restores the chosen side's mode.
      applyFileMode(abs, u.c.oursMode ?? u.c.theirsMode);
    }
    if (records.length > 0) {
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: conflictsVersion,
        conflicts: records.map((c) => ({ ...c, viewFlushed: true })),
      });
    }
    return records;
  });

  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastReconcileAt = new Date().toISOString();
  });

  return { base, conflicts };
}

async function finalizeCleanDefaultBranchDivergence(
  ctx: SdContext,
  opts: { publish: boolean; force?: boolean; label: string },
  branch: string,
  remote: string,
  target: string,
  ours: string,
  theirs: string,
  detail: ReconcileDetailFields,
): Promise<ResultSet | null> {
  const base = mergeBaseOf(ctx.repoRoot, ours, theirs);
  if (!base) {
    throw new SodaError({
      sdMessage: `soda: branch ${branch} and ${remote}/${target} have no common ancestor.`,
      hint: "These histories are unrelated; soda cannot merge them.",
    });
  }
  if (countOpened(ctx) > 0 && !opts.force) {
    throw new SodaError({
      sdMessage: `soda: cannot ${opts.label} into a merge with opened files.`,
      hint: "Run 'sd revert' first, or pass -f to force.",
    });
  }

  ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
  const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
  const merge = await mergeCommits(ctx.repoRoot, { base, ours, theirs }, scratchIndex);
  if (merge.conflicts.length > 0) {
    return null;
  }

  const upstream = `${remote}/${target}`;
  const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const ct = pal.commit.commitTree(
    resolver.gitConfigArgs(),
    merge.tree,
    `sd ${opts.label}: reconcile ${branch} with ${upstream}`,
    [ours, theirs],
    { cwd: ctx.repoRoot },
  );
  if (ct.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not create reconcile commit: ${ct.stderr.trim()}` });
  }
  const merged = ct.stdout.trim();
  if (!merged) {
    throw new SodaError({ sdMessage: "soda: could not create reconcile commit." });
  }

  updateRefCas(`refs/heads/${branch}`, merged, ours, ctx.repoRoot);
  const rr = await pal.worktree.resetHardAsync(merged, ctx.repoRoot);
  if (rr.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not update worktree to reconciled tip: ${rr.stderr.trim()}` });
  }

  const published = opts.publish
    ? await publishDefaultStreamBinding(ctx, remote, target, merged)
    : false;
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    updateStreamPrBinding(st, target, s.defaultBranch, published ? merged : theirs);
    s.streams[DEFAULT_STREAM] = st;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastKnownHEAD = merged;
    st.lastReconcileAt = new Date().toISOString();
  });

  return defaultStreamBindingRecord(
    ctx,
    opts.label,
    branch,
    remote,
    target,
    merged,
    "reconciled",
    true,
    published,
    published
      ? `Reconciled ${branch} with ${upstream} at ${merged} and published the result.`
      : `Reconciled ${branch} with ${upstream} locally at ${merged}.`,
    detail,
    [{ tag: "conflicts", value: 0 }],
  );
}

async function finalizeCleanStreamDivergence(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  stream: string,
  remote: string,
  target: string,
  ours: string,
  theirs: string,
  preserveBinding: boolean,
  recordedTarget: boolean,
): Promise<ResultSet | null> {
  const base = mergeBaseOf(ctx.repoRoot, ours, theirs);
  if (!base) {
    throw new SodaError({
      sdMessage: `soda: stream ${stream} and ${remote}/${target} have no common ancestor.`,
      hint: "These histories are unrelated; soda cannot merge them.",
    });
  }

  ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
  const upstream = `${remote}/${target}`;
  const merged = await withLock(ctx.workspaceDir, async (): Promise<string | null> => {
    const opened = countOpened(ctx);
    if (opened > 0) {
      if (opts.force) {
        return null;
      }
      throw new SodaError({
        sdMessage: `soda: cannot ${opts.label} stream ${stream} with opened files.`,
        hint: "Run 'sd revert' first, or pass -f to force.",
      });
    }

    const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
    const merge = await mergeCommits(ctx.repoRoot, { base, ours, theirs }, scratchIndex);
    if (merge.conflicts.length > 0) {
      return null;
    }

    const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
    const ct = pal.commit.commitTree(
      resolver.gitConfigArgs(),
      merge.tree,
      `sd ${opts.label}: reconcile stream ${stream} with ${upstream}`,
      [ours, theirs],
      { cwd: ctx.repoRoot },
    );
    if (ct.status !== 0) {
      throw new SodaError({ sdMessage: `soda: could not create reconcile commit: ${ct.stderr.trim()}` });
    }
    const commit = ct.stdout.trim();
    if (!commit) {
      throw new SodaError({ sdMessage: "soda: could not create reconcile commit." });
    }

    updateRefCas(`refs/sd/streams/${stream}`, commit, ours, ctx.repoRoot);
    const advance = opts.force
      ? await pal.worktree.resetHardAsync(commit, ctx.repoRoot)
      : await fastForwardHealingPhantoms(commit, ctx.repoRoot);
    if (advance.status !== 0) {
      throw new SodaError({ sdMessage: `soda: could not update worktree to reconciled tip: ${advance.stderr.trim()}` });
    }
    return commit;
  });
  if (!merged) {
    return null;
  }

  await mutateStreams(ctx.workspaceDir, (streams) => {
    const state = streams.streams[stream] ?? { name: stream, createdAt: new Date().toISOString() };
    state.tip = merged;
    if (!preserveBinding) {
      state.remote = remote;
      state.remoteBranch = target;
      updateStreamPrBinding(state, target, streams.defaultBranch, theirs);
    } else if (!recordedTarget && state.pr) {
      state.pr.lastSeenRemoteTip = theirs;
      state.pr.updatedAt = new Date().toISOString();
    }
    streams.streams[stream] = state;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (state) => {
    state.lastKnownHEAD = merged;
    state.lastReconcileAt = new Date().toISOString();
  });

  const rs = new ResultSet(opts.label);
  rs.addRecord(
    [
      { tag: "status", value: "merged" },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "commit", value: merged },
      { tag: "current", value: ours },
      { tag: "incoming", value: theirs },
      { tag: "worktreeUpdated", value: true },
      ...(opts.label === "pull" ? [{ tag: "pulled", value: revListCount(ours, theirs, ctx.repoRoot) }] : []),
      { tag: "conflicts", value: 0 },
    ],
    `Merged ${upstream} into stream ${stream} at ${merged}.`,
  );
  return rs;
}

async function recordBranchDivergence(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  stream: string,
  target: string,
  remote: string,
  ours: string,
  theirs: string,
  preserveBinding = false,
  recordedTarget = false,
): Promise<ResultSet> {
  const upstream = `${remote}/${target}`;
  const inspected = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  if (inspected.conflictPaths.length === 0) {
    const finalized = await finalizeCleanStreamDivergence(
      ctx,
      opts,
      stream,
      remote,
      target,
      ours,
      theirs,
      preserveBinding,
      recordedTarget,
    );
    if (finalized) {
      return finalized;
    }
  }

  // Name each side by its IDENTITY: the current side is the stream the worktree
  // is on; the other side is the remote branch being merged in.
  const currentRef: SideRef = {
    ref: stream,
    name: `stream ${stream}`,
    kind: "stream",
    location: "local",
    current: true,
    commit: ours,
  };
  const otherRef: SideRef = {
    ref: upstream,
    name: upstream,
    kind: "remote-branch",
    location: "remote",
    current: false,
    commit: theirs,
  };

  const { conflicts: records } = await recordMerge(ctx, {
    ours,
    theirs,
    origin: opts.publishOnContinue ? "sync-step" : "branch-divergence",
    currentRef,
    otherRef,
    targetRef: `refs/sd/streams/${stream}`,
    remote: { name: remote, branch: target, observedTip: theirs },
    label: opts.label,
    force: opts.force,
  });

  if (!preserveBinding) {
    // Bind the stream to the remote branch it diverged from (idempotent when the
    // stream was already bound). Do NOT touch lastPushedTip: that anchor authorizes
    // a later --force-with-lease and must mean "the tip WE published", never a tip
    // we merely merged against.
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream] ?? { name: stream, createdAt: new Date().toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, theirs);
      s.streams[stream] = st;
    });
  } else if (!recordedTarget) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream];
      if (st?.pr) {
        st.pr.lastSeenRemoteTip = theirs;
        st.pr.updatedAt = new Date().toISOString();
      }
    });
  }

  if (records.length === 0) {
    const finalized = await finalizeMerge(ctx, {});
    const commit = finalized.records[0]?.fields.find((field) => field.tag === "commit")?.value;
    const rs = new ResultSet(opts.label);
    rs.addRecord(
      [
        { tag: "status", value: "merged" },
        { tag: "stream", value: stream },
        { tag: "branch", value: target },
        { tag: "remote", value: remote },
        { tag: "upstream", value: upstream },
        { tag: "commit", value: commit ?? "" },
        { tag: "current", value: ours },
        { tag: "incoming", value: theirs },
        { tag: "worktreeUpdated", value: true },
        ...(opts.label === "pull" ? [{ tag: "pulled", value: revListCount(ours, theirs, ctx.repoRoot) }] : []),
        { tag: "conflicts", value: 0 },
      ],
      `Merged ${upstream} into stream ${stream} at ${commit}.`,
    );
    return rs;
  }

  const rs = new ResultSet(opts.label);
  const summary =
    `stream ${stream} and ${upstream} diverged: ${records.length} conflict(s) recorded. ` +
    `Resolve each file, then 'sd submit' to finalize the merge.`;
  rs.addRecord(
    [
      { tag: "status", value: records.length > 0 ? "conflicted" : "merged" },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "current", value: ours },
      { tag: "incoming", value: theirs },
      { tag: "conflicts", value: records.length },
    ],
    summary,
  );
  for (const c of records) {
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

async function recordDefaultBranchDivergence(
  ctx: SdContext,
  opts: { publish: boolean; force?: boolean; label: string },
  branch: string,
  remote: string,
  target: string,
  ours: string,
  theirs: string,
  detailOverride?: ReconcileDetailFields,
  origin: ConflictOrigin = opts.publish ? "sync-step" : "pull",
): Promise<ResultSet> {
  const upstream = `${remote}/${target}`;
  const currentRef: SideRef = {
    ref: branch,
    name: `branch ${branch}`,
    kind: "branch",
    location: "local",
    current: true,
    commit: ours,
  };
  const otherRef: SideRef = {
    ref: upstream,
    name: upstream,
    kind: "remote-branch",
    location: "remote",
    current: false,
    commit: theirs,
  };
  const inspected = inspectReconcilePlan(ctx.repoRoot, ours, theirs);

  if (inspected.conflictPaths.length === 0) {
    const finalized = await finalizeCleanDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, {
      reason: detailOverride?.reason,
      current: inspected.current,
      incoming: inspected.incoming,
      mergeBase: inspected.mergeBase,
      ahead: inspected.ahead,
      behind: inspected.behind,
      bindingRemote: detailOverride?.bindingRemote,
      bindingRemoteBranch: detailOverride?.bindingRemoteBranch,
      defaultBranchPresent: detailOverride?.defaultBranchPresent,
      unionedPaths: detailOverride?.unionedPaths ?? inspected.unionedPaths,
      integratedPaths: detailOverride?.integratedPaths ?? inspected.theirsOnlyPaths,
      conflictPaths: detailOverride?.conflictPaths ?? inspected.conflictPaths,
    });
    if (finalized) {
      return finalized;
    }
  }

  const { conflicts: records } = await recordMerge(ctx, {
    ours,
    theirs,
    origin,
    currentRef,
    otherRef,
    targetRef: `refs/heads/${branch}`,
    remote: { name: remote, branch: target, observedTip: theirs },
    label: opts.label,
    force: opts.force ?? false,
  });
  const transactionId = readMergeTransaction(ctx.workspaceDir, ctx.wtName)?.id ?? null;

  const rs = new ResultSet(opts.label);
  const summary =
    records.length > 0
      ? `${branch} and ${upstream} diverged: ${records.length} conflict(s) recorded. Resolve each file, then 'sd continue' to finalize the merge.`
      : `${branch} and ${upstream} diverged with no conflicts. Run 'sd continue' to finalize the merge.`;
  const fields: ResultField[] = [
    { tag: "status", value: records.length > 0 ? "conflicted" : "merged" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "tip", value: ours },
    { tag: "worktreeUpdated", value: true },
    { tag: "published", value: false },
    { tag: "conflicts", value: records.length },
  ];
  appendReconcileDetailFields(fields, {
    reason: detailOverride?.reason,
    current: inspected.current,
    incoming: inspected.incoming,
    mergeBase: inspected.mergeBase,
    ahead: inspected.ahead,
    behind: inspected.behind,
    transactionId,
    bindingRemote: detailOverride?.bindingRemote,
    bindingRemoteBranch: detailOverride?.bindingRemoteBranch,
    defaultBranchPresent: detailOverride?.defaultBranchPresent,
    unionedPaths: detailOverride?.unionedPaths ?? inspected.unionedPaths,
    integratedPaths: detailOverride?.integratedPaths ?? inspected.theirsOnlyPaths,
    conflictPaths: detailOverride?.conflictPaths ?? inspected.conflictPaths,
  });
  const eventId = ctx.globals.journalEventId;
  if (eventId) {
    fields.push({ tag: "eventId", value: eventId });
  }
  rs.addRecord(fields, summary);
  for (const c of records) {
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

function streamIntegrateRecord(
  label: string,
  stream: string,
  target: string,
  remote: string,
  tip: string,
  action: "up-to-date" | "ahead" | "fast-forward" | "refuse",
  worktreeUpdated: boolean,
  targetContained = false,
  pulled = 0,
): ResultSet {
  const upstream = `${remote}/${target}`;
  const text = targetContained
    ? `Target ${upstream} already contains the review commits.`
    : action === "up-to-date"
      ? `stream ${stream} is up to date with ${upstream}.`
      : action === "ahead"
        ? `stream ${stream} is ahead of ${upstream}; nothing to integrate.`
        : action === "fast-forward"
          ? `Integrated ${upstream} into stream ${stream} at ${tip}.`
          : `stream ${stream} and ${upstream} have diverged.`;
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: targetContained ? "target-contained" : action },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "tip", value: tip },
      { tag: "worktreeUpdated", value: worktreeUpdated },
      ...(label === "pull" && worktreeUpdated ? [{ tag: "pulled", value: pulled }] : []),
    ],
    text,
  );
  return rs;
}

/** A pending worktree edit set aside across a stream rebase and re-applied after. */
interface CarriedFile {
  repoRel: string;
  abs: string;
  cls: string[];
  action: string;
  /**
   * Merge "ours" input. For an unresolved carried conflict this is the stored
   * original side (not the markered worktree), which is what keeps repeated
   * pulls single-level. null means the file was opened for delete.
   */
  work: Buffer | null;
  /** Merge base: pre-rebase HEAD (or stored conflict base). null = added. */
  oldHead: Buffer | null;
  /** Actual pre-pull worktree bytes, restored verbatim if the rebase aborts. */
  liveWork: Buffer | null;
}

function openedEntries(ctx: SdContext): Array<{ repoRel: string; action: string; cls: string[] }> {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  // A file whose chunks are split across changelists appears under each of them.
  // The carry operates per FILE (chunk ownership lives in pending.json and is
  // preserved across the rebase), so capture each path exactly once, but keep
  // EVERY owning changelist so conflict metadata is not decided by iteration
  // order. Capturing a path twice would let the first clean step corrupt the
  // second capture and drop the edit.
  const seen = new Map<string, { repoRel: string; action: string; cls: string[] }>();
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const f of ch.files) {
      const repoRel = depotToRepoRel(f.depotPath);
      const existing = seen.get(repoRel);
      if (existing) {
        if (!existing.cls.includes(cl)) {
          existing.cls.push(cl);
        }
      } else {
        seen.set(repoRel, { repoRel, action: f.action, cls: [cl] });
      }
    }
  }
  return [...seen.values()];
}

/**
 * Capture each opened file's worktree and pre-rebase HEAD bytes, then restore
 * the path to its HEAD state so `git rebase` runs on a clean tree.
 *
 * For a path that already carries an UNRESOLVED conflict (a stored conflict and
 * worktree markers still present), the stored `ours`/`base` sides are the truth,
 * not the markered worktree text. Re-merging from those original sides is what
 * keeps repeated pulls single-level instead of nesting markers inside markers
 * (the jj model). Once the user resolves the markers, the live worktree is used
 * normally and the conflict clears.
 */
function captureCarried(
  ctx: SdContext,
  opened: Array<{ repoRel: string; action: string; cls: string[] }>,
  prior: Map<string, CarryConflict>,
): CarriedFile[] {
  const carried: CarriedFile[] = [];
  for (const { repoRel, action, cls } of opened) {
    const abs = path.join(ctx.repoRoot, repoRel);
    const liveWork = fs.existsSync(abs) ? fs.readFileSync(abs) : null;
    // The captured sides are merged against the worktree bytes above and are
    // written back to the worktree afterwards, so HEAD is captured in the form
    // git checks out. Capturing a raw blob makes every line differ under eol
    // conversion, LFS or a custom filter, which silently discards the carried
    // edit instead of merging it.
    const liveHead = readHeadWorktreeForm(ctx.repoRoot, repoRel);

    const p = prior.get(repoRel);
    // Reuse the stored sides only when the worktree still holds exactly what we
    // materialized — i.e. the user has not touched the markers. Then re-merging
    // from the original sides keeps the conflict single-level. The moment the
    // user edits the markered file, those edits become the new "ours" and are
    // preserved instead of discarded.
    const untouchedConflict =
      p !== undefined &&
      liveWork !== null &&
      (p.materialized != null
        ? liveWork.toString("base64") === p.materialized
        : hasConflictMarkers(liveWork));
    let work: Buffer | null;
    let oldHead: Buffer | null;
    if (untouchedConflict) {
      work = p!.ours === null ? null : Buffer.from(p!.ours, "base64");
      oldHead = p!.base === null ? null : Buffer.from(p!.base, "base64");
    } else {
      work = liveWork;
      oldHead = liveHead;
    }
    carried.push({ repoRel, abs, cls, action, work, oldHead, liveWork });
  }
  return carried;
}

/** Clean each carried path to the current HEAD so `git rebase` runs on a clean tree. */
function cleanCarried(ctx: SdContext, carried: CarriedFile[]): void {
  for (const c of carried) {
    const liveHead = readHeadBlob(ctx.repoRoot, c.repoRel);
    if (liveHead === null) {
      if (fs.existsSync(c.abs)) {
        fs.rmSync(c.abs);
      }
    } else {
      pal.worktree.checkoutPath("HEAD", c.repoRel, ctx.repoRoot);
    }
  }
}

/** Serialize a captured carry to the durable journal shape. */
function carryToJournalFiles(carried: CarriedFile[]): CarryJournalFile[] {
  return carried.map((c) => ({
    repoRel: c.repoRel,
    cls: c.cls,
    action: c.action,
    base: c.oldHead === null ? null : c.oldHead.toString("base64"),
    ours: c.work === null ? null : c.work.toString("base64"),
  }));
}

/** Reconstruct the carried files from a journal so reapplyCarried can re-run. */
function journalToCarried(ctx: SdContext, j: CarryJournal): CarriedFile[] {
  return j.files.map((f) => ({
    repoRel: f.repoRel,
    abs: path.join(ctx.repoRoot, f.repoRel),
    cls: f.cls,
    action: f.action,
    work: f.ours === null ? null : Buffer.from(f.ours, "base64"),
    oldHead: f.base === null ? null : Buffer.from(f.base, "base64"),
    liveWork: null,
  }));
}

/** Restore the actual pre-pull worktree bytes (used when a rebase aborts). */
function restoreCarried(carried: CarriedFile[]): void {
  for (const c of carried) {
    if (c.liveWork === null) {
      if (fs.existsSync(c.abs)) {
        fs.rmSync(c.abs);
      }
    } else {
      fs.mkdirSync(path.dirname(c.abs), { recursive: true });
      fs.writeFileSync(c.abs, c.liveWork);
    }
  }
}

function toB64(b: Buffer | null): string | null {
  return b === null ? null : b.toString("base64");
}

/**
 * Re-apply each carried pending edit onto the new base. The outcome is decided
 * by an explicit state table over (oldHead, work, newHead) so every conflict
 * shape — edit/edit, add/add, delete/modify, modify/delete — is lossless:
 *
 *   - A clean, disjoint re-apply writes (or deletes) the file directly.
 *   - A conflict records a structured {base, ours, theirs} `CarryConflict` so no
 *     side is discarded, and DEFERS the worktree marker bytes to the caller.
 *
 * The marker writes are deferred (not written here) so the caller can persist
 * the conflict record to conflicts.json BEFORE the markers reach the worktree.
 * That ordering is the crash-atomicity guarantee: a crash between the two leaves
 * a record with no markers, which the submit/pack/shelve gate already refuses,
 * rather than markers with no record, which would leak raw marker text. The
 * clean re-applies above are non-conflict content with no record, so writing
 * them inline is safe.
 *
 * Returns the structured conflicts (empty when every carry re-applied cleanly)
 * and the deferred marker writes the caller must flush after the record.
 */
type ReapplyCarriedResultContract = {
  conflicts: CarryConflict[];
  markerWrites: Array<{ abs: string; bytes: Buffer }>;
};
function reapplyCarried(ctx: SdContext, carried: CarriedFile[]): ReapplyCarriedResultContract {
  const conflicts: CarryConflict[] = [];
  const markerWrites: Array<{ abs: string; bytes: Buffer }> = [];
  const now = new Date().toISOString();
  for (const c of carried) {
    const newHead = readHeadWorktreeForm(ctx.repoRoot, c.repoRel);
    const base = c.oldHead;
    const ours = c.work;
    const theirs = newHead;

    const outcome = mergeTips(ctx.repoRoot, { base, ours, theirs });
    if (outcome.kind === "clean-delete") {
      if (fs.existsSync(c.abs)) {
        fs.rmSync(c.abs);
      }
      continue;
    }
    if (outcome.kind === "clean-write") {
      // Every side of this merge is already in the worktree's checkout form, so
      // the result is written as-is. Routing it through writeWorktreeFiltered
      // would smudge bytes that were never cleaned, which double-applies a
      // non-idempotent filter. This mirrors the conflict path below, which also
      // writes its marker bytes directly.
      fs.mkdirSync(path.dirname(c.abs), { recursive: true });
      fs.writeFileSync(c.abs, outcome.bytes);
      continue;
    }

    // Conflict: record the structured conflict (including the exact bytes that
    // WILL be materialized so a later pull can tell an untouched conflict from
    // one the user has started editing) and defer the worktree marker write.
    markerWrites.push({ abs: c.abs, bytes: outcome.markerBytes });
    conflicts.push({
      path: c.repoRel,
      cls: c.cls,
      base: toB64(base),
      ours: toB64(ours),
      theirs: toB64(theirs),
      materialized: outcome.markerBytes.toString("base64"),
      viewFlushed: false,
      createdAt: now,
    });
  }
  return { conflicts, markerWrites };
}

/** Flush the deferred conflict marker bytes into the worktree. */
function writeMarkers(markerWrites: Array<{ abs: string; bytes: Buffer }>): void {
  for (const m of markerWrites) {
    fs.mkdirSync(path.dirname(m.abs), { recursive: true });
    fs.writeFileSync(m.abs, m.bytes);
  }
}

/**
 * Reconcile a named stream: rebase its commits onto the advanced default-branch
 * tip. It fetches the requested remote and fast-forwards the local default when
 * needed. Rebase conflicts are first-class, so the stream is left untouched and
 * conflicted paths are reported. Stream publishing is handled separately and is
 * refused here rather than silently skipped.
 */
/**
 * Recover an interrupted carry from the durable journal (case 1). The journal
 * exists only when a prior reconcile crashed AFTER capturing `ours` but BEFORE
 * the conflict record became durable, so `ours` survives only here. Abort any
 * half-finished rebase to a definite HEAD, then re-apply `ours` from the journal
 * onto the current tip exactly as a normal reconcile would: a re-apply that
 * conflicts materializes the structured record plus markers, a clean one simply
 * restores `ours` to the worktree. Either way `ours` is never lost. After this
 * the caller falls through to the normal reconcile, which rebases the restored
 * `ours` if the interrupted run had not yet done so.
 */
async function recoverCarryJournal(ctx: SdContext): Promise<boolean> {
  if (!carryJournalExists(ctx.workspaceDir, ctx.wtName)) {
    return false;
  }
  return withLock(ctx.workspaceDir, async () => {
    const journal = readCarryJournal(ctx.workspaceDir, ctx.wtName);
    if (!journal) {
      return false;
    }
    // Drop any half-finished rebase so HEAD is a definite commit before re-apply.
    pal.merge.rebaseAbort(ctx.repoRoot);
    const carried = journalToCarried(ctx, journal);
    const { conflicts, markerWrites } = reapplyCarried(ctx, carried);
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 1, conflicts });
    writeMarkers(markerWrites);
    if (conflicts.length > 0) {
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: 1,
        conflicts: conflicts.map((c) => ({ ...c, viewFlushed: true })),
      });
    }
    deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
    return true;
  });
}

async function streamReconcile(ctx: SdContext, opts: ReconcileRunOpts, stream: string): Promise<ResultSet> {
  const state = readStreams(ctx.workspaceDir);
  const defaultBranch = state.defaultBranch ?? "main";
  const remote = opts.remote ?? "origin";

  // Recover from an interrupted prior reconcile FIRST, before any early return or
  // fresh capture, so the carried edit is never dropped. Preview (-n) must never
  // mutate the worktree, so it skips recovery.
  //   - A durable carry journal means a crash BEFORE the conflict record existed
  //     (ours lived only in memory): re-apply ours from the journal (case 1).
  //   - viewFlushed:false on a record means a crash AFTER the record but before
  //     the markers: re-materialize the view from the record (case 2).
  if (!opts.preview) {
    // After recovering an interrupted carry, re-run auto-discovery so a restored
    // edit that buildContext's earlier pass pruned (it briefly looked clean at the
    // rebased base) is re-opened and the fall-through reconcile carries it.
    if (await recoverCarryJournal(ctx)) {
      await autoDiscoverPending(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
    }
    healCarriedConflicts(ctx);
  }

  // `sd sync` cannot publish a named stream. Refuse rather than degrade it to a
  // local rebase that never pushes.
  if (opts.publish) {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label} cannot publish stream ${stream} yet (stream publishing is detached-HEAD state).`,
      hint: "Use 'sd pull' to rebase the stream onto the latest base, or check out a branch before running 'sd sync'.",
    });
  }

  // Determine the base tip the stream will rebase onto. When a remote applies,
  // fetch it and prefer the remote default tip when it fast-forwards the local
  // default. Preview computes against this prospective tip without moving refs;
  // a live reconcile advances the local default ref to it.
  const remoteApplies = hasConfiguredOrigin(ctx, remote);
  const localDefault = revParse(`refs/heads/${defaultBranch}`, ctx.repoRoot);
  let defaultTip = localDefault;
  if (remoteApplies) {
    const fr = fetchUpstream(remote, defaultBranch, ctx.repoRoot);
    if (fr.kind === "fatal") {
      throw new SodaError({
        sdMessage: `soda: sd ${opts.label}: git fetch ${opts.remote} ${defaultBranch} failed: ${fr.stderr.trim()}`,
        hint: "Check the remote name and network connectivity.",
      });
    }
    if (
      fr.kind === "ok" &&
      fr.tip &&
      localDefault &&
      fr.tip !== localDefault &&
      pal.history.isAncestor(localDefault, fr.tip, ctx.repoRoot)
    ) {
      // Record the prospective base only. The local default ref is advanced
      // after the opened-files guard passes, so a refused pull never leaves a
      // partially fast-forwarded branch behind.
      defaultTip = fr.tip;
    }
  }

  const streamTip = revParse("HEAD", ctx.repoRoot);

  if (!defaultTip || !streamTip) {
    return streamRebasedRecord(opts.label, stream, defaultBranch, streamTip, 0, true);
  }
  const oldBase = mergeBaseOf(ctx.repoRoot, defaultTip, streamTip);
  // Already sitting on (or ahead of) the latest default tip: nothing to rebase.
  if (!oldBase || oldBase === defaultTip) {
    const ahead = revListCount(defaultTip, streamTip, ctx.repoRoot);
    return streamRebasedRecord(opts.label, stream, defaultBranch, streamTip, ahead, true);
  }

  if (opts.preview) {
    const behind = revListCount(streamTip, defaultTip, ctx.repoRoot);
    const ahead = revListCount(oldBase, streamTip, ctx.repoRoot);
    const rs = new ResultSet(opts.label);
    rs.addRecord(
      [
        { tag: "status", value: "preview" },
        { tag: "stream", value: stream },
        { tag: "onto", value: defaultBranch },
        { tag: "behind", value: behind },
        { tag: "ahead", value: ahead },
      ],
      `would rebase stream ${stream} (${ahead} commit(s)) onto ${defaultBranch} (${behind} new commit(s)).`,
    );
    return rs;
  }

  // Pending (uncommitted) chunk-owned work is carried across the rebase rather
  // than refused: capture it, run the rebase on a clean tree, then re-apply it
  // onto the new base. This is the jj model — a reconcile that holds work in
  // progress carries it forward instead of halting.
  const opened = openedEntries(ctx);

  // Advance the local default to the fetched tip before rebasing the stream.
  if (defaultTip !== localDefault) {
    pal.refs.updateRef(`refs/heads/${defaultBranch}`, defaultTip, ctx.repoRoot);
  }

  return withLock(ctx.workspaceDir, async (): Promise<
    { newTip: string | null; carryConflicts: CarryConflict[] } | { conflictPaths: string[] }
  > => {
    // Read the prior conflict record INSIDE the lock so a concurrent pull cannot
    // hand us a stale snapshot while it is mid-materialization. captureAndClean
    // reuses untouched prior sides, so this must be the truth at rebase time.
    const priorConflicts = new Map<string, CarryConflict>(
      readConflicts(ctx.workspaceDir, ctx.wtName).conflicts.map((c) => [c.path, c]),
    );
    const carried = captureCarried(ctx, opened, priorConflicts);
    // Persist the carry to the durable journal BEFORE cleaning the worktree, so a
    // crash anywhere between here and the first conflict-record write can recover
    // `ours` instead of finalizing the rebased base. The journal is deleted once
    // the record is durable (case 2 / viewFlushed takes over from there).
    writeCarryJournal(ctx.workspaceDir, ctx.wtName, carryToJournalFiles(carried));
    cleanCarried(ctx, carried);
    const rb = pal.merge.rebaseOnto(defaultTip, oldBase, "HEAD", ctx.repoRoot);
    if (rb.status !== 0) {
      // First-class conflict: capture the unmerged paths, then abort so git is
      // never left mid-rebase and the stream tip and worktree are restored. The
      // stream's commits are not lost; they remain at refs/sd/streams/<stream>.
      const unmerged = pal.diff.unmergedNames(ctx.repoRoot);
      const conflictPaths = unmerged.stdout
        .split("\n")
        .map((p) => p.trim())
        .filter((p) => p.length > 0);
      pal.merge.rebaseAbort(ctx.repoRoot);
      // Put the carried pending edits back so an aborted rebase loses nothing.
      restoreCarried(carried);
      deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
      return { conflictPaths };
    }
    const newTip = revParse("HEAD", ctx.repoRoot);
    if (newTip) {
      pal.refs.updateRef(`refs/sd/streams/${stream}`, newTip, ctx.repoRoot);
    }
    // Re-apply the carried pending edits onto the new base. A pending edit that
    // overlaps the rebased base becomes a structured conflict record plus a
    // DEFERRED worktree marker write; nothing is aborted or dropped.
    const { conflicts: carryConflicts, markerWrites } = reapplyCarried(ctx, carried);
    // Persist the conflict record BEFORE the worktree markers, both inside the
    // held WORKSPACE lock. The ordering is the crash-atomicity guarantee: a crash
    // between the two leaves a record with no markers, which submit/pack/shelve
    // already refuse, instead of markers with no record, which would leak raw
    // marker text. writeConflictsDirect skips locking because we hold WORKSPACE;
    // mutateConflicts would re-lock it and deadlock.
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 1, conflicts: carryConflicts });
    // The conflict record is durable now: `ours` is recoverable from it (case 2),
    // so the pre-record journal has done its job and is dropped.
    deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
    await awaitConflictBarrier(ctx.workspaceDir);
    writeMarkers(markerWrites);
    // Markers are now in the worktree: flip the durable viewFlushed flag so a
    // later resolve to the base is treated as a real user resolution, not crash
    // residue. A crash between the marker flush and this write leaves
    // viewFlushed:false with markers present, which heal treats as a no-op (it
    // only re-materializes when markers are absent).
    if (carryConflicts.length > 0) {
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: 1,
        conflicts: carryConflicts.map((c) => ({ ...c, viewFlushed: true })),
      });
    }
    return { newTip, carryConflicts };
  }).then(async (outcome) => {
    if ("conflictPaths" in outcome) {
      // Persist the conflict so a follow-up sd command can surface it; the stream
      // tip is intentionally left untouched.
      await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
        s.lastReconcileAt = new Date().toISOString();
      });
      return streamConflictRecord(opts.label, stream, defaultBranch, outcome.conflictPaths);
    }
    const newTip = outcome.newTip;
    // Workspace updates run AFTER the outer lock releases (mutateStreams and
    // mutateState take their own locks), mirroring submit's pattern. The
    // conflict record is NOT written here; it was persisted atomically with the
    // worktree markers inside the WORKSPACE critical section above.
    await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.streams[stream]) {
        s.streams[stream].tip = newTip ?? undefined;
      }
    });
    await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
      s.lastKnownHEAD = newTip;
      s.lastReconcileAt = new Date().toISOString();
    });
    const ahead = newTip ? revListCount(defaultTip, newTip, ctx.repoRoot) : 0;
    if (outcome.carryConflicts.length > 0) {
      const paths = outcome.carryConflicts.map((c) => c.path);
      return streamCarriedConflictRecord(opts.label, stream, defaultBranch, newTip, ahead, paths);
    }
    return streamRebasedRecord(
      opts.label, stream, defaultBranch, newTip, ahead, false,
      revListCount(streamTip, defaultTip, ctx.repoRoot),
    );
  });
}

/**
 * First-class rebase conflict: one `kind:"status"` summary record plus one
 * `kind:"conflict"` record per unmerged path. The stream tip is unchanged and
 * git is not left mid-rebase; the caller resolves the overlap on the default
 * branch and re-runs.
 */
function streamConflictRecord(
  label: string,
  stream: string,
  onto: string,
  paths: string[],
): ResultSet {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "kind", value: "status" },
      { tag: "status", value: "conflicted" },
      { tag: "stream", value: stream },
      { tag: "onto", value: onto },
      { tag: "conflicts", value: paths.length },
    ],
    `Rebasing stream ${stream} onto ${onto} conflicts in ${paths.length} file(s); stream left untouched.`,
  );
  for (const p of paths) {
    rs.addRecord(
      [
        { tag: "kind", value: "conflict" },
        { tag: "path", value: p },
      ],
      `  conflict: ${p}`,
    );
  }
  return rs;
}

function streamRebasedRecord(
  label: string,
  stream: string,
  onto: string,
  tip: string | null,
  ahead: number,
  noop: boolean,
  pulled = 0,
): ResultSet {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: noop ? "up-to-date" : "rebased" },
      { tag: "stream", value: stream },
      { tag: "onto", value: onto },
      { tag: "commit", value: tip ?? "" },
      { tag: "ahead", value: ahead },
      ...(label === "pull" && !noop ? [{ tag: "pulled", value: pulled }] : []),
    ],
    noop
      ? `Stream ${stream} is up to date with ${onto}.`
      : `Rebased stream ${stream} onto ${onto} at ${tip}.`,
  );
  return rs;
}

/**
 * The stream rebased cleanly, but a carried pending edit overlapped the new base
 * and was materialized as worktree conflict markers. The rebase still succeeds
 * (jj model): one summary record marking the conflicted carry plus one
 * `kind:"conflict"` record per path. The caller resolves the markers in place;
 * each conflicted file stays a normal opened edit afterward.
 */
function streamCarriedConflictRecord(
  label: string,
  stream: string,
  onto: string,
  tip: string | null,
  ahead: number,
  paths: string[],
): ResultSet {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "kind", value: "status" },
      { tag: "status", value: "conflicted" },
      { tag: "stream", value: stream },
      { tag: "onto", value: onto },
      { tag: "commit", value: tip ?? "" },
      { tag: "ahead", value: ahead },
      { tag: "conflicts", value: paths.length },
    ],
    `Rebased stream ${stream} onto ${onto} at ${tip}; ${paths.length} carried edit(s) conflicted and were left as worktree markers to resolve.`,
  );
  for (const p of paths) {
    rs.addRecord(
      [
        { tag: "kind", value: "conflict" },
        { tag: "path", value: p },
      ],
      `  conflict: ${p}`,
    );
  }
  return rs;
}

function mergeBaseOf(repoRoot: string, a: string, b: string): string | null {
  const r = pal.history.mergeBase(a, b, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}

function previewReconcile(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  branch: string,
  remote: string,
  localRef = "HEAD",
  stream?: string,
): ResultSet {
  const upstreamLabel = `${remote}/${branch}`;
  const fr = fetchUpstream(remote, branch, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${branch} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  const ours = revParse(localRef, ctx.repoRoot);

  // An unborn branch (no commits yet) has nothing to reconcile or publish. The
  // real engine errors with "local branch <branch> has no commits", so the
  // preview must mirror that instead of inventing a 0-commit would-publish.
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: sd ${opts.label}: local branch ${branch} has no commits.` });
  }

  // Upstream branch does not exist yet. The real path publishes ours (sync) or
  // reports we are ahead (pull); it is never up to date. Every local commit is
  // unpublished, so the whole branch is ahead.
  if (fr.kind === "missing") {
    const ahead = countCommits(localRef, ctx.repoRoot);
    return previewRecord(
      opts,
      branch,
      upstreamLabel,
      0,
      ahead,
      missingUpstreamText(opts, branch, upstreamLabel, ahead),
      stream,
    );
  }

  const theirs = fr.tip;
  if (!theirs || theirs === ours) {
    return upToDate(opts.label, branch, upstreamLabel, stream);
  }
  const behind = revListCount(ours, theirs, ctx.repoRoot);
  const ahead = revListCount(theirs, ours, ctx.repoRoot);
  const parts: string[] = [];
  if (behind > 0) {
    parts.push(`would pull ${behind} commit(s) from ${upstreamLabel}`);
  }
  if (ahead > 0 && opts.publish) {
    parts.push(`would push ${ahead} commit(s) to ${upstreamLabel}`);
  } else if (ahead > 0) {
    parts.push(`${ahead} local commit(s) ahead of ${upstreamLabel}`);
  }
  const text = parts.length > 0 ? parts.join("; ") + "." : `${branch} is up to date with ${upstreamLabel}.`;
  return previewRecord(opts, branch, upstreamLabel, behind, ahead, text, stream);
}

function previewRecord(
  opts: ReconcileRunOpts,
  branch: string,
  upstreamLabel: string,
  behind: number,
  ahead: number,
  text: string,
  stream?: string,
): ResultSet {
  const rs = new ResultSet(opts.label);
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      ...(stream ? [{ tag: "stream", value: stream }] : []),
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      { tag: "behind", value: behind },
      { tag: "ahead", value: ahead },
    ],
    text,
  );
  return rs;
}

function missingUpstreamText(opts: ReconcileRunOpts, branch: string, upstreamLabel: string, ahead: number): string {
  if (opts.publish) {
    return `would publish ${branch} to ${upstreamLabel} (upstream branch does not exist yet).`;
  }
  return `${ahead} local commit(s) ahead of ${upstreamLabel} (upstream branch does not exist yet).`;
}

function runFetchOnly(
  ctx: SdContext,
  opts: ReconcileRunOpts,
  head: { sha: string | null; ref: string | null },
  stream: string,
): ResultSet {
  let remote: string;
  let target: string;
  if (head.ref) {
    const branch = head.ref.replace(/^refs\/heads\//, "");
    ({ remote, target } = resolveDefaultStreamBinding(ctx, stream, opts, branch));
  } else {
    // Detached HEAD on a named stream: fetch the branch the stream tracks (or
    // the one the caller named), defaulting to the configured default branch.
    const binding = readStreams(ctx.workspaceDir).streams[stream];
    target = opts.streamBranch ?? binding?.remoteBranch ?? DEFAULT_STREAM;
    remote = opts.remoteExplicit && opts.remote ? opts.remote : (binding?.remote ?? "origin");
  }
  const upstream = `${remote}/${target}`;

  // No remote to fetch from is not an error for a read-only fetch; report it
  // plainly rather than inventing a tip or failing.
  if (!hasConfiguredOrigin(ctx, remote)) {
    const rs = new ResultSet(opts.label);
    rs.addRecord(
      [
        { tag: "status", value: "up-to-date" },
        { tag: "remote", value: remote },
        { tag: "upstream", value: upstream },
        { tag: "behind", value: 0 },
        { tag: "worktreeUpdated", value: false },
        { tag: "published", value: false },
      ],
      `No remote '${remote}' is configured; nothing to fetch.`,
    );
    return rs;
  }

  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label} -e: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }

  const tip = fr.kind === "ok" ? fr.tip : null;
  const ours = revParse("HEAD", ctx.repoRoot);
  const behind = tip && ours ? revListCount(ours, tip, ctx.repoRoot) : 0;

  const rs = new ResultSet(opts.label);
  const fields: ResultField[] = [
    { tag: "status", value: tip ? "fetched" : "up-to-date" },
    { tag: "remote", value: remote },
    { tag: "upstream", value: upstream },
    { tag: "fetched", value: tip },
    { tag: "behind", value: behind },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false },
  ];
  const text = tip
    ? behind > 0
      ? `Fetched ${upstream} at ${tip}. ${target} is ${behind} commit(s) behind. Run sd pull to integrate.`
      : `Fetched ${upstream} at ${tip}. ${target} is up to date.`
    : `Fetched ${upstream}; the remote branch does not exist yet.`;
  rs.addRecord(fields, text);
  return rs;
}

function upToDate(label: string, branch: string, upstreamLabel: string, stream?: string): ResultSet {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: "up-to-date" },
      ...(stream ? [{ tag: "stream", value: stream }] : []),
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      ...(label === "sync" ? [{ tag: "pulled", value: 0 }, { tag: "pushed", value: 0 }] : []),
    ],
    `${branch} is up to date with ${upstreamLabel}.`,
  );
  return rs;
}

function mapReconcileError<TUnparsed>(err: TUnparsed, label: string): Error {
  if (!(err instanceof ReconcileError)) {
    return err instanceof Error ? err : new Error(String(err));
  }
  switch (err.code) {
    case "conflict": {
      const list = err.paths.map((p) => `\n\t${p} - changed on both sides`).join("");
      return new SodaError({
        sdMessage: `soda: cannot ${label}; ${err.paths.length} path(s) conflict.${list}`,
        hint: "Reconcile these files by hand, commit, then run sd " + label + " again.",
      });
    }
    case "worktree-blocked":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Commit or revert your local changes, or pass -f to discard them.",
      });
    case "fetch-failed":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Check the remote name and network connectivity.",
      });
    case "push-failed":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Check push permissions for the remote.",
      });
    case "unrelated-histories":
      return new SodaError({ sdMessage: `soda: ${err.message}` });
    case "no-upstream":
      return new SodaError({ sdMessage: `soda: ${err.message}` });
    case "exhausted":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "The upstream is changing rapidly. Run sd " + label + " again.",
      });
    default:
      return new SodaError({ sdMessage: `soda: ${err.message}` });
  }
}

function buildResult(
  r: ReconcileOutcome,
  label: string,
  publish: boolean,
  repoRoot: string,
  currentTip: string | null,
  stream?: string,
): ResultSet {
  const rs = new ResultSet(label);
  const includePulled = label === "sync" || (label === "pull" && r.worktreeUpdated);
  const pulled = includePulled && currentTip && r.upstreamTip ? revListCount(currentTip, r.upstreamTip, repoRoot) : 0;
  const pushed = r.pushed
    ? (r.upstreamTip ? revListCount(r.upstreamTip, r.newSha, repoRoot) : countCommits(r.newSha, repoRoot))
    : 0;
  const combined = r.oursOnlyPaths.length + r.theirsOnlyPaths.length;
  const fields = [
    { tag: "status", value: r.status },
    ...(stream ? [{ tag: "stream", value: stream }] : []),
    { tag: "branch", value: r.branch },
    { tag: "remote", value: r.remote },
    { tag: "upstream", value: r.upstreamLabel },
    { tag: "commit", value: r.newSha },
    ...(includePulled ? [{ tag: "pulled", value: pulled }] : []),
    // `pushed` only makes sense on the publishing path. sd pull never pushes,
    // so emitting an always-false field there is just noise.
    ...(publish ? [{ tag: "pushed", value: label === "sync" ? pushed : r.pushed }] : []),
    { tag: "worktree", value: r.worktreeUpdated },
    { tag: "attempts", value: r.attempts },
    { tag: "unioned", value: r.unionedPaths.length },
    { tag: "combined", value: combined },
  ];
  rs.addRecord(fields, renderText(r, combined));
  return rs;
}

function renderText(r: ReconcileOutcome, combined: number): string {
  switch (r.status) {
    case "up-to-date":
      return `${r.branch} is up to date with ${r.upstreamLabel}.`;
    case "fast-forward":
      return `Fast-forwarded ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "ahead":
      return `${r.branch} is ahead of ${r.upstreamLabel}. Run sd push (or sd sync) to publish.`;
    case "published":
      return `Published ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "already-ahead":
      return `Pushed ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "reconciled": {
      const tail = r.pushed
        ? `${r.branch} now at ${r.newSha} (pushed).`
        : `${r.branch} now at ${r.newSha} (local). Run sd push to publish.`;
      return (
        `Reconciled ${r.branch} with ${r.upstreamLabel}.\n` +
        `Unioned ${r.unionedPaths.length} file(s); combined ${combined} file(s) in ${r.attempts} attempt(s).\n` +
        tail
      );
    }
    default:
      return `${r.branch}: ${r.status}.`;
  }
}
