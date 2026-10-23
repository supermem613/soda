import { fs } from "../platform/hostFs.js";
import crypto from "node:crypto";
import path from "node:path";
import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeFunction, isRuntimeString } from "../domain/runtime-type.js";

import { StructuredResult } from "../domain/StructuredResult.js";
import { formatErrorJson, structuredFragments } from "../formatters/index.js";
import { productionHost } from "../platform/host.js";
import { getActivePerf } from "../platform/perf.js";
import { ensureDisabledGitHooksEmpty } from "../platform/proc.js";
import { findRepoRoot, isWorkspaceInitialized, repoWorkspaceDir } from "../workspace/paths.js";
import { pal } from "../git/pal.js";
import { mainGitDir, readHeadDirect, worktreeName } from "../git/head.js";
import { originUrl, phantomEditPathsFromStatus, repositoryFromRemoteUrl, revListCount, caseCollidingEntries, dirtyCollisionVariant } from "../git/plumbing.js";
import type { StatusV2EditMetadata } from "../git/plumbing.js";
import type { CaseCollision } from "../git/caseCollision.js";
import { fileVisibleForChangelist, normalizePath, pendingRecordBlocksDefaultDiscovery, readPending, readPendingStaleOpenedDiagnostics } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readStreams } from "../workspace/streams.js";
import { resolveBindingRemoteTip } from "../workspace/remoteTip.js";
import { resolveStreamIdentity } from "../workspace/streamIdentity.js";
import { listShelves } from "../workspace/shelves-list.js";
import { createStreamingStringFieldHasher, LazyJsonArray } from "../util/streamingJsonHash.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { orphanedSidequestEntryByPath, sidequestEntryForWorktree, type SidequestRegistryEntry } from "../sidequest/active.js";
import type { CarryConflict } from "../domain/types.js";
import type { PendingState, SdGlobalOpts, StreamIdentityDiagnostic } from "../domain/types.js";

function extractCommandOpts(args: unknown[]) {
  const maybeCommand = /* SAFETY: asserted as { opts?: () => JsonObject; parent?: { opts?: () => JsonObject } } | undefined. */ args[1] as { opts?: () => JsonObject; parent?: { opts?: () => JsonObject } } | undefined;
  if (maybeCommand && isRuntimeFunction(maybeCommand.opts)) {
    const merged = {};
    let current: typeof maybeCommand | undefined = maybeCommand;
    while (current) {
      if (isRuntimeFunction(current.opts)) {
        const currentOpts = current.opts();
        Object.assign(merged, currentOpts);
      }
      current = /* SAFETY: asserted as typeof maybeCommand | undefined. */ current.parent as typeof maybeCommand | undefined;
    }
    return merged;
  }
  const first = args[0];
  if (first && isObjectOrNull(first) && !Array.isArray(first)) {
    return first;
  }
  return {};
}

/**
 * sd status — soda's canonical local snapshot. It is deliberately not routed
 * through buildContext: status is the cheap read primitive for prompts, VS Code,
 * vdiff, and agents, so observing it must never mutate pending state, run a
 * network-risk operation, or materialize full diffs.
 *
 * It is also the ONLY repo-scoped command that answers on a git repo soda has
 * never initialized: it returns a git-only degraded snapshot flagged
 * `initialized: false` and never creates the `.sd` workspace. Every other
 * repo-scoped command is gated and fails loud until `sd init` runs. Once the
 * workspace exists status reports `initialized: true` with the full soda state.
 *
 * The JSON `data` object is self-describing: it carries a `summary` record,
 * per-file records, and conflict records so an agent can consume it without
 * positional assumptions.
 */
export function registerStatus(globals: SdGlobalOpts) {
  return async (...args: unknown[]) => {
    type AssertionContract = { summary?: boolean };
const opts = /* SAFETY: asserted as AssertionContract. */ extractCommandOpts(args) as AssertionContract;
    const summary = opts.summary === true;
    const io = globals.host ?? productionHost;
    // Status skips withContext/buildContext; still clear the shared empty-hooks
    // dir so a zero-spawn status cannot leave LFS pollution for the next trusted
    // git call (same invariant as withContext entry).
    ensureDisabledGitHooksEmpty();
    try {
      const rs = await buildStatus(globals, { summary });
      await statusPerfSpanAsync("status:write-output", async () => {
        for (const fragment of structuredFragments(rs)) {
          io.out(fragment);
          const saturated = io.outBackpressure?.();
          if (saturated) {
            await saturated;
          }
        }
      });
    } catch (err) {
      if (err instanceof Error && "sdMessage" in err) {
        io.out(formatErrorJson("status", /* SAFETY: asserted as Parameters<typeof formatErrorJson>[1]. */ err as Parameters<typeof formatErrorJson>[1]));
        io.setExitCode(1);
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      io.err(`soda: internal error: ${msg}\n`);
      io.setExitCode(2);
    }
  };
}

/**
 * Wrap a status stage in a perf span so `sd status -z` (or the repo perf
 * toggle) records where wall time goes. When perf capture is off getActivePerf
 * returns undefined and this is a straight pass-through with no measurable cost,
 * so the instrumentation is safe to keep on the hot path permanently.
 */
function statusPerfSpan<T, TUnparsed>(name: string, fn: () => T, payload?: TUnparsed): T {
  const perf = getActivePerf();
  if (!perf) {
    return fn();
  }
  perf.startSpan(name, payload);
  try {
    return fn();
  } finally {
    perf.endSpan(name);
  }
}

/** Async twin of statusPerfSpan: the span closes when the promise settles, not when it is created. */
async function statusPerfSpanAsync<T, TUnparsed>(name: string, fn: () => Promise<T>, payload?: TUnparsed): Promise<T> {
  const perf = getActivePerf();
  if (!perf) {
    return fn();
  }
  perf.startSpan(name, payload);
  try {
    return await fn();
  } finally {
    perf.endSpan(name);
  }
}

interface StatusSummaryCounts {
  added: number;
  changed: number;
  deleted: number;
  total: number;
  pendingSeen: Set<string>;
}

interface StatusGitState {
  upstream: string;
  ahead: number;
  behind: number;
  changedPaths: Set<string> | null;
  discovered: StatusFile[];
  caseCollisions: CaseCollision[];
  token: string;
  summaryCounts?: StatusSummaryCounts;
}

interface StreamBindingState {
  attachedRef?: string;
  branch?: string;
  remote?: string;
  remoteBranch?: string;
  pr?: {
    sourceRef?: string;
    targetRef?: string;
    targetSource?: string;
    lastSeenRemoteTip?: string;
  };
}

interface StatusStreamIdentity {
  stream: string;
  identity: string;
  attachedRef: string | null;
  branch: string | null;
  diagnostics: StreamIdentityDiagnostic[];
}

interface StatusFile {
  cl: string;
  action: string;
  path: string;
  type: string;
  auto: boolean;
}

interface StatusBlockMetadata {
  blockedOperations: string[];
  reason?: string;
  markedAt?: string;
}

interface StatusMainRepo {
  root: string;
  name: string;
  repository: string | null;
  remoteUrl: string | null;
  [key: string]: JsonValue | undefined;
}

function statusMainRepo(mainRepoRoot: string): StatusMainRepo {
  const remoteUrl = originUrl(mainRepoRoot);
  const repository = repositoryFromRemoteUrl(remoteUrl);
  return {
    root: mainRepoRoot,
    name: repository ? repository.split("/").at(-1)! : path.basename(mainRepoRoot),
    repository,
    remoteUrl,
  };
}

function statusMainRepoRoot(repoRoot: string): string {
  try {
    return path.dirname(mainGitDir(repoRoot));
  } catch {
    return repoRoot;
  }
}

/**
 * Projections handed to LazyJsonArray outlive the function that builds the
 * result: the array is stored in the StructuredResult and is not read until the
 * emitter walks it. A projection written inline would be allocated in the
 * enclosing context and would therefore retain every local in that scope,
 * including `gitState` with its full changedPaths set and discovered array. On
 * a 975k-entry worktree that measured as ~220MB of live heap that should have
 * been released when buildStatus returned. Declaring them at module scope means
 * they capture nothing and the builder frame dies on return.
 */
const projectFileRecord = (file: StatusFile) => ({
  cl: file.cl,
  action: file.action,
  path: file.path,
  type: file.type,
  auto: file.auto,
});

async function buildStatus(globals: SdGlobalOpts, options?: { summary?: boolean }): Promise<StructuredResult> {
  const summary = options?.summary === true;
  const cwd = globals.workingDir ?? process.cwd();
  const homeDir = globals.host?.homeDir();
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(cwd);
  } catch (notInRepoErr) {
    // An empty orphaned husk (a from-inside finish that removed both the worktree
    // checkout and its `.git` link, awaiting the reclaim sweep) no longer resolves
    // as a git repo, so findRepoRoot fails here. status is the one command that
    // must still describe such a husk for what it is, so consult the registry by
    // path before surfacing a bare not-in-git error.
    const dangling = orphanedSidequestEntryByPath(cwd, homeDir);
    if (dangling) {
      const huskRoot = dangling.path ? path.resolve(dangling.path) : path.resolve(cwd);
      const huskWtName = dangling.wtName ?? dangling.name ?? path.basename(huskRoot);
      return buildOrphanedSidequestStatus(huskRoot, huskWtName, dangling, { summary });
    }
    throw notInRepoErr;
  }
  const wtName = worktreeName(repoRoot);
  if (!isWorkspaceInitialized(repoRoot)) {
    return buildGitOnlyStatus(repoRoot, wtName, homeDir, { summary });
  }
  // An orphaned sidequest is a terminal husk: a from-inside finish hollowed its
  // checkout (or an abandon left it pinned), keeping `.git` so the dir still
  // resolves as an initialized worktree. Its branch/stream/opened state describes
  // a line of work that no longer lives here, so reporting the normal live
  // snapshot reads as if the sidequest were active. Present it for what it is: a
  // finished/abandoned sidequest awaiting reclaim, carrying its full sidequest
  // state and nothing that pretends the worktree is live.
  const orphaned = sidequestEntryForWorktree(repoRoot, wtName, homeDir);
  if (orphaned?.state === "orphaned") {
    return buildOrphanedSidequestStatus(repoRoot, wtName, orphaned, { summary });
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const url = originUrl(repoRoot);
  const mainRepo = statusMainRepo(statusMainRepoRoot(repoRoot));
  const head = readHeadDirect(repoRoot);
  const streamsState = readStreams(workspaceDir, { wtName });
  const streamIdentity = resolveStreamIdentity(repoRoot, workspaceDir, wtName, { ensureDefaultStream: true });
  const stream = streamIdentity.currentStreamName;
  const identity = resolveStatusStreamIdentity(streamsState, stream, head, streamIdentity.diagnostics);
  const binding = /* SAFETY: asserted as StreamBindingState | undefined. */ streamsState.streams[stream] as StreamBindingState | undefined;
  const pending = statusPerfSpan("status:read-pending", () => readPending(workspaceDir, wtName));
  const diagnostics = statusPerfSpan("status:stale-diagnostics", () => readPendingStaleOpenedDiagnostics(pending, repoRoot));
  const gitState = await readStatusGitState(repoRoot, pending, { summary });
  const files = summary
    ? undefined
    : statusPerfSpan(
      "status:current-files",
      () => currentStatusFiles(repoRoot, pending, gitState.changedPaths, gitState.discovered),
    );
  const caseCollisions = gitState.caseCollisions.map((c) => {
    const dirtyPath = dirtyCollisionVariant(repoRoot, c);
    return {
      path: c.lowerKey,
      dir: c.dir,
      variants: c.variants.map((v) => v.path),
      dirtyPath,
      hint: `sd revert ${dirtyPath} -f`,
    };
  });
  const carried = readConflicts(workspaceDir, wtName).conflicts;
  const conflicts = carried.length;
  let opened: number;
  let defaultOpened: number;
  let changelists: number;
  let addedCount: number;
  let changedCount: number;
  let deletedCount: number;
  if (summary) {
    // Fold the pending records into the streamed discovered counts without
    // materializing either list. The auto default-changelist visibility filter
    // that the full path applies via changedPaths is reproduced here with the
    // set of pending keys git reported as changed during the same stream.
    const sc = gitState.summaryCounts!;
    let pendingTotal = 0;
    let pendingDefault = 0;
    const pendingNamed = new Set<string>();
    let pendingAdded = 0;
    let pendingChanged = 0;
    let pendingDeleted = 0;
    for (const [cl, ch] of Object.entries(pending.changelists)) {
      for (const file of ch.files) {
        if (!fileVisibleForChangelist(pending, repoRoot, cl, file)) {
          continue;
        }
        const key = statusFileKey(repoRoot, file.workspacePath);
        if (cl === DEFAULT_CL && file.auto && !sc.pendingSeen.has(key)) {
          continue;
        }
        pendingTotal += 1;
        if (cl === DEFAULT_CL) {
          pendingDefault += 1;
        } else {
          pendingNamed.add(cl);
        }
        if (file.action === "add") {
          pendingAdded += 1;
        } else if (file.action === "delete") {
          pendingDeleted += 1;
        } else {
          pendingChanged += 1;
        }
      }
    }
    opened = pendingTotal + sc.total;
    defaultOpened = pendingDefault + sc.total;
    changelists = pendingNamed.size + (defaultOpened > 0 ? 1 : 0);
    addedCount = pendingAdded + sc.added;
    changedCount = pendingChanged + sc.changed;
    deletedCount = pendingDeleted + sc.deleted;
  } else {
    defaultOpened = files!.filter((file) => file.cl === DEFAULT_CL).length;
    const namedChangelists = new Set(files!.filter((file) => file.cl !== DEFAULT_CL).map((file) => file.cl));
    changelists = namedChangelists.size + (defaultOpened > 0 ? 1 : 0);
    const actions = countActions(files!);
    opened = files!.length;
    addedCount = actions.added;
    changedCount = actions.changed;
    deletedCount = actions.deleted;
  }
  const shelves = listShelves(workspaceDir).length;
  const clean = opened === 0 && conflicts === 0 && caseCollisions.length === 0;
  const blockedSubmit = Object.entries(pending.changelists)
    .filter(([, ch]) => readStatusBlockMetadata(ch).blockedOperations.some((operation) => operation.toLowerCase() === "submit"))
    .map(([cl]) => cl)
    .sort((left, right) => left.localeCompare(right));
  const upstream = gitState.upstream;
  const prView = binding?.pr
    ? {
      sourceRef: binding.pr.sourceRef ?? "",
      targetRef: binding.pr.targetRef ?? "",
      targetSource: binding.pr.targetSource ?? "",
      lastSeenRemoteTip: binding.pr.lastSeenRemoteTip ?? "",
    }
    : undefined;
  const sodaStateToken = statusPerfSpan("status:soda-state-token", () => hashJson({
    counts: {
      opened,
      defaultOpened,
      changelists,
      added: addedCount,
      changed: changedCount,
      deleted: deletedCount,
      staleOpened: diagnostics.length,
      conflicts,
      shelves,
    },
    conflicts: carried.map((conflict) => [conflict.path, conflict.cls]),
    caseCollisions: caseCollisions.map((c) => [c.path, c.dirtyPath]),
    stream,
    remote: binding?.remote ?? "",
    remoteBranch: binding?.remoteBranch ?? "",
    prSourceRef: binding?.pr?.sourceRef ?? "",
    prTargetRef: binding?.pr?.targetRef ?? "",
    prTargetSource: binding?.pr?.targetSource ?? "",
    prLastSeenRemoteTip: binding?.pr?.lastSeenRemoteTip ?? "",
    blockedSubmit,
  }));
  const snapshotToken = hashJson({
    head: head.sha ?? "",
    sodaState: sodaStateToken,
  });

  const remoteTip = resolveBindingRemoteTip(repoRoot, binding);
  const headShaForCounts = head.sha ?? "";
  const ahead = remoteTip && headShaForCounts ? revListCount(remoteTip, headShaForCounts, repoRoot) : gitState.ahead;
  const behind = remoteTip && headShaForCounts ? revListCount(headShaForCounts, remoteTip, repoRoot) : gitState.behind;
  const summaryView = {
    repoRoot,
    worktree: wtName,
    initialized: true,
    branch: identity.branch,
    stream,
    // Prompt consumers need the expected branch for a stream to decide whether
    // showing `branch` alongside `stream` adds information or just noise.
    // streamsState is already in memory here, so this costs no extra read.
    defaultBranch: streamsState.defaultBranch ?? "main",
    identity: identity.identity,
    streamIdentity: identity.identity,
    attachedRef: identity.attachedRef,
    remote: binding?.remote ?? "",
    remoteBranch: binding?.remoteBranch ?? "",
    head: head.sha ?? "",
    upstream,
    remoteUrl: url,
    repository: repositoryFromRemoteUrl(url),
    mainRepo,
    ahead,
    behind,
    clean,
    changelists,
    defaultOpened,
    staleOpened: diagnostics.length,
    opened,
    added: addedCount,
    changed: changedCount,
    deleted: deletedCount,
    conflicts,
    shelves,
    snapshotToken,
    sodaStateToken,
  };
  if (prView) {
    Object.assign(summaryView, { pr: prView });
  }
  if (blockedSubmit.length > 0) {
    Object.assign(summaryView, { blockedSubmit });
  }

  // Projected on demand rather than materialized. A second full-size array of
  // record objects alongside `files` was the largest remaining duplicate on a
  // worktree with hundreds of thousands of pending entries. Draining is safe
  // because nothing reads `files` after this object is built: the tokens and
  // the conflict list are already computed above.
  const fileRecords = summary
    ? undefined
    : new LazyJsonArray(files!, projectFileRecord, true);

  const output = summary
    ? { summary: summaryView }
    : {
      summary: summaryView,
      files: fileRecords!,
      conflicts: buildStatusConflicts(carried, files!),
      caseCollisions,
      diagnostics,
    };

  return new StructuredResult("status", output);
}

/**
 * The git-only degraded snapshot for a repo soda has never initialized. It reads
 * git state exclusively: HEAD, upstream ahead/behind, and the working-tree
 * changes git already tracks. It never touches `.sd` (no pending, streams,
 * conflicts, or shelves exist yet) and never creates it. The `initialized: false`
 * flag tells consumers this is the pre-init view, and the changelist/stream shape
 * mirrors the full snapshot so a prompt can render it without special-casing.
 */
async function buildGitOnlyStatus(repoRoot: string, wtName: string, homeDir?: string, options?: { summary?: boolean }): Promise<StructuredResult> {
  const head = readHeadDirect(repoRoot);
  const url = originUrl(repoRoot);
  const mainRepo = statusMainRepo(statusMainRepoRoot(repoRoot));
  const gitState = await readStatusGitState(repoRoot, /* SAFETY: asserted as PendingState. */ { changelists: {} } as PendingState);
  const files = [...gitState.discovered].sort((left, right) => left.path.localeCompare(right.path));
  const attachedRef = head.ref ? head.ref.replace(/^refs\/heads\//, "") : null;
  const actions = countActions(files);
  const clean = files.length === 0;
  const defaultOpened = files.length;
  const sodaStateToken = hashJson({
    counts: {
      opened: files.length,
      defaultOpened,
      changelists: defaultOpened > 0 ? 1 : 0,
      added: actions.added,
      changed: actions.changed,
      deleted: actions.deleted,
      staleOpened: 0,
      conflicts: 0,
      shelves: 0,
    },
    conflicts: [],
    caseCollisions: [],
    stream: DEFAULT_STREAM,
    remoteBranch: "",
    prSourceRef: "",
    prTargetRef: "",
    prLastSeenRemoteTip: "",
    blockedSubmit: [],
  });
  const snapshotToken = hashJson({
    head: head.sha ?? "",
    sodaState: sodaStateToken,
  });

  const summaryView: JsonObject = {
    repoRoot,
    worktree: wtName,
    initialized: false,
    branch: attachedRef,
    stream: DEFAULT_STREAM,
    // A plain git repo has no soda stream registry, so the branch is the whole
    // identity. Emit the field anyway to keep one summary shape for consumers.
    defaultBranch: "main",
    identity: DEFAULT_STREAM,
    streamIdentity: DEFAULT_STREAM,
    attachedRef,
    remote: "",
    remoteBranch: "",
    head: head.sha ?? "",
    upstream: gitState.upstream,
    remoteUrl: url,
    repository: repositoryFromRemoteUrl(url),
    mainRepo,
    ahead: gitState.ahead,
    behind: gitState.behind,
    clean,
    changelists: defaultOpened > 0 ? 1 : 0,
    defaultOpened,
    staleOpened: 0,
    opened: files.length,
    added: actions.added,
    changed: actions.changed,
    deleted: actions.deleted,
    conflicts: 0,
    shelves: 0,
    snapshotToken,
    sodaStateToken,
  };
  attachOrphanedSidequestSummary(summaryView, repoRoot, wtName, homeDir);

  const fileRecords = files.map((file) => ({
    cl: file.cl,
    action: file.action,
    path: file.path,
    type: file.type,
    auto: file.auto,
  }));

  const output = options?.summary === true
    ? { summary: summaryView }
    : {
      summary: summaryView,
      files: fileRecords,
      conflicts: [],
      diagnostics: [],
    };

  return new StructuredResult("status", output);
}

/**
 * HEAD sha for an orphaned husk. A hollowed husk keeps its `.git` link and has a
 * readable HEAD; an empty husk (finish removed the checkout AND the link) has
 * none. Report the head when the link is present, otherwise report no head so the
 * terminal-husk snapshot still succeeds instead of failing to resolve a git dir
 * that no longer exists.
 */
function orphanHuskHeadSha(repoRoot: string): string {
  if (!fs.existsSync(path.join(repoRoot, ".git"))) {
    return "";
  }
  return readHeadDirect(repoRoot).sha ?? "";
}

function buildOrphanedSidequestStatus(repoRoot: string, wtName: string, entry: SidequestRegistryEntry, options?: { summary?: boolean }): StructuredResult {
  const headSha = orphanHuskHeadSha(repoRoot);
  const mergeCommit = entry.mergedCommit ?? entry.mergeCommit;
  const finished = Boolean(mergeCommit);
  const mainRepo = statusMainRepo(entry.repoRoot ? path.resolve(entry.repoRoot) : repoRoot);
  const reclaimHint = finished
    ? `This sidequest was finished and folded as ${mergeCommit}; its worktree is now an orphaned husk. Leave the sidequest directory before running 'sd sidequest reclaim'. Reclaim it with 'sd sidequest reclaim' or start a new sidequest. For broader repo-scoped stray audits, run 'sd doctor fix'.`
    : "This sidequest was abandoned; its worktree is now an orphaned husk. Leave the sidequest directory before running 'sd sidequest reclaim'. Reclaim it with 'sd sidequest reclaim' or start a new sidequest. For broader repo-scoped stray audits, run 'sd doctor fix'.";

  // A terminal husk carries its full sidequest state and nothing that pretends the
  // worktree is a live line of work. `terminal`/`sidequestState` are the
  // discriminators a prompt or agent checks before reading any other field.
  const summaryView: JsonObject = {
    repoRoot,
    worktree: wtName,
    initialized: true,
    terminal: true,
    clean: true,
    head: headSha,
    sidequestState: "orphaned",
    sidequestOutcome: finished ? "finished" : "abandoned",
    sidequestName: entry.name ?? "",
    sidequestStream: entry.stream ?? "",
    sidequestOriginStream: entry.originStream ?? "",
    mainRepo,
    reclaimHint,
  };
  if (entry.baseSha) {
    summaryView.sidequestBase = entry.baseSha;
  }
  if (entry.owner) {
    summaryView.sidequestOwner = entry.owner;
  }
  if (mergeCommit) {
    summaryView.mergeCommit = mergeCommit;
    summaryView.mergedCommit = mergeCommit;
  }

  const output = options?.summary === true
    ? { summary: summaryView }
    : {
      summary: summaryView,
      files: [],
      conflicts: [],
      diagnostics: [],
    };

  return new StructuredResult("status", output);
}

function readStatusBlockMetadata(ch: { blocks?: Array<{ op?: string; reason?: string | null }> | undefined }): StatusBlockMetadata {
  const blocks = Array.isArray(ch.blocks) ? ch.blocks : [];
  const submitBlocks = blocks.filter((block) => block?.op === "submit");
  const reason = submitBlocks
    .map((block) => block.reason)
    .find((value): value is string => isRuntimeString(value) && value.length > 0);
  const metadata: StatusBlockMetadata = {
    blockedOperations: submitBlocks.length > 0 ? ["submit"] : [],
  };
  if (reason !== undefined) {
    metadata.reason = reason;
  }
  return metadata;
}

function attachOrphanedSidequestSummary(summaryView: JsonObject, repoRoot: string, wtName: string, homeDir?: string): void {
  const sidequest = sidequestEntryForWorktree(repoRoot, wtName, homeDir);
  if (sidequest?.state !== "orphaned") {
    return;
  }
  const mergeCommit = sidequest.mergedCommit ?? sidequest.mergeCommit;
  Object.assign(summaryView, {
    sidequestState: "orphaned",
    sidequestName: sidequest.name ?? "",
    reclaimHint: "Leave the sidequest directory before running 'sd sidequest reclaim'. Reclaim this orphaned sidequest with 'sd sidequest reclaim' or start a new sidequest. For broader repo-scoped stray audits, run 'sd doctor fix'.",
  });
  if (mergeCommit) {
    summaryView.mergeCommit = mergeCommit;
    summaryView.mergedCommit = mergeCommit;
  }
}

function resolveStatusStreamIdentity(
  streamsState: ReturnType<typeof readStreams>,
  stream: string,
  head: ReturnType<typeof readHeadDirect>,
  diagnostics: StreamIdentityDiagnostic[],
): StatusStreamIdentity {
  const binding = /* SAFETY: asserted as StreamBindingState | undefined. */ streamsState.streams[stream] as StreamBindingState | undefined;
  const attachedRef = binding?.attachedRef ?? binding?.branch ?? (stream === DEFAULT_STREAM && head.ref ? head.ref.replace(/^refs\/heads\//, "") : null);
  const normalizedRef = attachedRef ? attachedRef.replace(/^refs\/heads\//, "") : null;
  return {
    stream,
    identity: stream,
    attachedRef: normalizedRef,
    branch: normalizedRef,
    diagnostics,
  };
}

function currentStatusFiles(
  repoRoot: string,
  pending: PendingState,
  changedPaths: Set<string> | null,
  discovered: StatusFile[],
): StatusFile[] {
  const files: StatusFile[] = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (!fileVisibleForChangelist(pending, repoRoot, cl, file)) {
        continue;
      }
      const key = statusFileKey(repoRoot, file.workspacePath);
      if (changedPaths && cl === DEFAULT_CL && file.auto && !changedPaths.has(key)) {
        continue;
      }
      files.push({
        cl,
        action: file.action,
        path: path.relative(repoRoot, file.workspacePath).split(path.sep).join("/"),
        type: file.type,
        auto: file.auto === true,
      });
    }
  }
  // Discovered entries are appended into the same array rather than spread into
  // a new one. On a million-entry worktree the extra spread was a second
  // full-size array held live at the same time as the first.
  for (const entry of discovered) {
    files.push(entry);
  }
  return files.sort((left, right) =>
    left.cl.localeCompare(right.cl) || left.path.localeCompare(right.path),
  );
}

/**
 * Builds the normalized dedup key for a discovered git-status entry. The key is
 * repo-relative rather than absolute: every entry in one status run shares the
 * same repo root, so scoping the key to `rel` dedups identically while avoiding
 * a second long string per entry. On a 975k-entry worktree that absolute key was
 * one of the largest retained allocations. It also skips path.resolve and the
 * separator rewrite normalizePath would do, which together cost ~3.5s at that
 * size. `rel` is a repo-relative, forward-slashed git path with no `.`/`..`
 * segments, so this is exactly normalizePath(rel).
 */
export function discoveredEntryKey(rel: string, isWin32: boolean): string {
  const canonical = rel.normalize("NFC");
  return isWin32 ? canonical.toLowerCase() : canonical;
}

/** Folds a pending record's absolute workspace path into the discovered key space. */
function statusFileKey(repoRoot: string, workspacePath: string): string {
  return normalizePath(path.relative(repoRoot, workspacePath));
}

async function readStatusGitState(repoRoot: string, pending: PendingState, options?: { summary?: boolean }): Promise<StatusGitState> {
  const summary = options?.summary === true;
  // Keys throughout this function are repo-relative (see discoveredEntryKey), so
  // pending entries are folded into the same space before they are compared.
  const alreadyOpened = statusPerfSpan("status:already-opened-index", () => new Set(
    Object.entries(pending.changelists)
      .flatMap(([cl, ch]) => ch.files
        .filter((file) => pendingRecordBlocksDefaultDiscovery(pending, repoRoot, cl, file))
        .map((file) => statusFileKey(repoRoot, file.workspacePath))),
  ));

  let upstream = "";
  let ahead = 0;
  let behind = 0;
  const changedPaths = new Set<string>();
  const discovered = new Map<string, StatusFile>();
  const discoveredEditMetadata = new Map<string, StatusV2EditMetadata>();
  const isWin32 = process.platform === "win32";
  // Summary mode counts as the git stream flows and never materializes the
  // per-path discovered map, so peak memory stays flat as the untracked count
  // grows. The dominant workload is untracked adds, which are pure counter
  // increments. Edit and delete paths are few and are retained only so the same
  // phantom-edit and case-collision adjustments the full path makes can be
  // reproduced on the counts.
  let summaryAdded = 0;
  let summaryDeleted = 0;
  const summaryEditKeys = new Map<string, string>();
  const summaryEditMetadata = new Map<string, StatusV2EditMetadata>();
  const summaryPendingSeen = new Set<string>();

  // The freshness token stays sha256 over JSON.stringify({ stdout: <whole git
  // output> }), byte for byte. Feeding the hasher chunk by chunk reproduces
  // those exact bytes without ever holding the git output or its JSON encoding,
  // which is what keeps peak memory flat on a million-entry worktree.
  const tokenHasher = createStreamingStringFieldHasher("stdout");

  const handleEntry = (entry: string): void => {
    if (!entry) {
      return;
    }
    if (entry.startsWith("# ")) {
      const [key, ...rest] = entry.slice(2).split(" ");
      const value = rest.join(" ");
      if (key === "branch.upstream") {
        upstream = value;
      } else if (key === "branch.ab") {
        const [aheadStr, behindStr] = value.split(/\s+/);
        ahead = parseSignedCount(aheadStr);
        behind = parseSignedCount(behindStr);
      }
      return;
    }

    const parsed = parseStatusV2Entry(entry);
    if (!parsed) {
      return;
    }
    const rel = parsed.path.split("\\").join("/");
    if (rel === ".sd" || rel.startsWith(".sd/")) {
      return;
    }
    const metadata: StatusV2EditMetadata = { ...parsed, path: rel };
    const key = discoveredEntryKey(rel, isWin32);
    const action = classifyStatusAction(parsed.xy);
    if (summary) {
      if (alreadyOpened.has(key)) {
        summaryPendingSeen.add(key);
        return;
      }
      if (action === "add") {
        summaryAdded += 1;
      } else if (action === "delete") {
        summaryDeleted += 1;
      } else {
        summaryEditKeys.set(key, rel);
        summaryEditMetadata.set(key, metadata);
      }
      return;
    }
    changedPaths.add(key);
    if (alreadyOpened.has(key)) {
      return;
    }
    const next: StatusFile = {
      cl: DEFAULT_CL,
      action: classifyStatusAction(parsed.xy),
      path: rel,
      type: "unknown",
      auto: true,
    };
    const prev = discovered.get(key);
    discovered.set(key, prev ? mergeStatusActions(repoRoot, rel, prev, next) : next);
    if (action === "edit") {
      discoveredEditMetadata.set(key, metadata);
    }
  };

  // Entries are NUL-separated and a chunk boundary lands anywhere, so a partial
  // trailing entry is carried into the next chunk.
  let carry = "";
  const streamResult = await statusPerfSpanAsync("status:parse-git-entries", () =>
    pal.index.statusBranchStream(repoRoot, (text) => {
      tokenHasher.push(text);
      let start = 0;
      for (;;) {
        const boundary = text.indexOf("\0", start);
        if (boundary === -1) {
          break;
        }
        handleEntry(carry + text.slice(start, boundary));
        carry = "";
        start = boundary + 1;
      }
      carry += text.slice(start);
    }),
  );

  if (streamResult.status !== 0) {
    const unavailable: StatusGitState = {
      upstream: "", ahead: 0, behind: 0, changedPaths: null, discovered: [], caseCollisions: [], token: "git-status-unavailable",
    };
    if (summary) {
      unavailable.summaryCounts = { added: 0, changed: 0, deleted: 0, total: 0, pendingSeen: summaryPendingSeen };
    }
    return unavailable;
  }
  // git -z terminates every entry, so a non-empty carry means trailing output
  // with no terminator. String.split would have yielded it as a final element.
  handleEntry(carry);

  // Content-truth guard (mirrors autoDiscovery): git status v2 reports a file
  // modified from a stale non-zero index stat even when its filtered content
  // equals HEAD. Such phantom edits have an empty diff and must not surface as
  // opened. Drop discovered edits absent from git's own HEAD diff. Costs one
  // `git diff` spawn only when discovered edits exist; explicit pending records
  // are unaffected because they are not part of `discovered`.
  const editEntries = summary ? [] : [...discovered.entries()].filter(([, f]) => f.action === "edit");
  if (summary) {
    if (summaryEditKeys.size > 0) {
      const phantoms = phantomEditPathsFromStatus(repoRoot, [...summaryEditMetadata.values()]);
      for (const [key, rel] of [...summaryEditKeys]) {
        if (phantoms.has(rel)) {
          summaryEditKeys.delete(key);
          summaryEditMetadata.delete(key);
        }
      }
    }
  } else if (editEntries.length > 0) {
    const phantoms = phantomEditPathsFromStatus(repoRoot, editEntries.map(([key, f]) => discoveredEditMetadata.get(key) ?? {
      path: f.path,
      xy: ".M",
    }));
    for (const [key, f] of editEntries) {
      if (phantoms.has(f.path)) {
        discovered.delete(key);
        discoveredEditMetadata.delete(key);
      }
    }
  }
  // Index-level case collision: two tracked entries differ only by case, so a
  // case-insensitive filesystem holds at most one physical file. The present
  // file reports as a spurious edit against its sibling's blob. Never surface it
  // as an opened edit; report it structurally so the user resolves it with
  // `sd revert <path> -f`.
  const caseCollisions = statusPerfSpan("status:case-collisions", () => caseCollidingEntries(repoRoot));
  for (const c of caseCollisions) {
    for (const v of c.variants) {
      const vk = normalizePath(v.path);
      if (summary) {
        summaryEditKeys.delete(vk);
      } else {
        discovered.delete(vk);
      }
    }
  }
  const token = statusPerfSpan("status:git-state-token", () => tokenHasher.digest());
  if (summary) {
    const changed = summaryEditKeys.size;
    return {
      upstream,
      ahead,
      behind,
      changedPaths: null,
      discovered: [],
      caseCollisions,
      token,
      summaryCounts: {
        added: summaryAdded,
        changed,
        deleted: summaryDeleted,
        total: summaryAdded + changed + summaryDeleted,
        pendingSeen: summaryPendingSeen,
      },
    };
  }
  return {
    upstream,
    ahead,
    behind,
    changedPaths,
    discovered: [...discovered.values()],
    caseCollisions,
    token,
  };
}

function mergeStatusActions(repoRoot: string, rel: string, prev: StatusFile, next: StatusFile): StatusFile {
  if (prev.action === next.action) {
    return prev;
  }
  return {
    ...prev,
    action: fs.existsSync(path.join(repoRoot, rel)) ? "edit" : "delete",
  };
}

function parseStatusV2Entry(entry: string): StatusV2EditMetadata | null {
  if (entry.startsWith("? ")) {
    return { xy: "??", path: entry.slice(2) };
  }
  if (entry.startsWith("1 ")) {
    const parts = entry.split(" ");
    if (parts.length < 9) {
      return null;
    }
    return {
      xy: parts[1] ?? "",
      mH: parts[3],
      mI: parts[4],
      mW: parts[5],
      hH: parts[6],
      hI: parts[7],
      path: parts.slice(8).join(" "),
    };
  }
  return null;
}

function parseSignedCount(value: string | undefined): number {
  if (!value) {
    return 0;
  }
  return parseInt(value.replace(/^[+-]/, ""), 10) || 0;
}

function classifyStatusAction(xy: string): "add" | "edit" | "delete" {
  const x = xy[0];
  const y = xy[1];
  if (x === "?" && y === "?") {
    return "add";
  }
  if (x === "D" || y === "D") {
    return "delete";
  }
  if (x === "A") {
    return "add";
  }
  return "edit";
}

type CountActionsResultContract = { added: number; changed: number; deleted: number };
function countActions(files: Array<{ action: string }>): CountActionsResultContract {
  let added = 0;
  let changed = 0;
  let deleted = 0;
  for (const file of files) {
    if (file.action === "add") {
      added += 1;
    } else if (file.action === "delete") {
      deleted += 1;
    } else {
      changed += 1;
    }
  }
  return { added, changed, deleted };
}

function buildStatusConflicts(conflicts: CarryConflict[], files: StatusFile[]): Array<{ path: string; cls: string[] }> {
  return conflicts.map((conflict) => {
    const owners = liveConflictOwners(files, conflict.path);
    return { path: conflict.path, cls: owners.length > 0 ? owners : conflict.cls };
  });
}

function liveConflictOwners(files: StatusFile[], conflictPath: string): string[] {
  return files
    .filter((file) => file.path === conflictPath)
    .map((file) => file.cl);
}

function hashJson<TUnparsed>(value: TUnparsed): string {
  return crypto.createHash("sha256").update(JSON.stringify(value)).digest("hex");
}
