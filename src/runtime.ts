import path from "node:path";
import { fs } from "./platform/hostFs.js";
import type { OperationLockMode } from "./platform/operationLock.js";
import type { BuildContextOpts, SdContext } from "./context.js";
import { ResultSet } from "./domain/ResultSet.js";
import { StructuredResult } from "./domain/StructuredResult.js";
import { formatErrorJson, resultOrStructuredFragments, type SuccessEnvelopeMeta } from "./formatters/index.js";
import { OUTPUT_PREVIEW_CAP_BYTES } from "./journal/limits.js";
import { SodaError } from "./errors.js";
import { assertUnsubmitRecoveryAccess, buildContext } from "./context.js";
import type { SdGlobalOpts, UndoWorktreeRecorder } from "./domain/types.js";
import { DEPOT_PREFIX, workspaceToDepot, depotToWorkspace, depotToRepoRel } from "./domain/depotPath.js";
import { productionHost, type PlatformHost } from "./platform/host.js";
import { guardedMutation, withUnsubmitGuard } from "./workspace/carryJournal.js";
import { repoIdentity, type RepoIdentity } from "./workspace/repoIdentity.js";
import { appendRecord } from "./journal/log.js";
import { journalDir } from "./journal/paths.js";
import { newJournalEventId } from "./journal/eventId.js";
import { JOURNAL_SCHEMA_VERSION, type JournalBeginRecord, type JournalEndRecord, type JournalSentinelRecord } from "./journal/types.js";
import { ensureSdExcluded, findRepoRoot, isWorkspaceInitialized, repoWorkspaceDir } from "./workspace/paths.js";
import { notInitialized } from "./errors.js";
import { profileJournalDir } from "./config/paths.js";
import { readHeadDirect, worktreeName } from "./git/head.js";
import { buildGlobalContext, type GlobalCtx } from "./context.js";
import { currentStream, readStreams } from "./workspace/streams.js";
import { DEFAULT_STREAM } from "./domain/types.js";
import {
  beginUndoCapture,
  createUndoWorktreeRecorder,
  finishUndoCapture,
  isUndoCaptureIntentionallySkipped,
  type UndoCaptureHandle,
} from "./journal/undo.js";
import { isJournalCaptureExempt } from "./journal/captureContract.js";
import { ensureDisabledGitHooksEmpty } from "./platform/proc.js";
import { isRuntimeString } from "./domain/runtime-type.js";

export { depotToRepoRel };

export interface JournalCapture {
  dir: string;
  eventId: string;
  startedAtMs: number;
  command: string;
  argv: string[];
  worktree: string | null;
  repoRoot?: string;
  workspaceDir?: string;
  homeDir: string;
  recovery?: JournalBeginRecord["recovery"];
  undo?: UndoCaptureHandle;
  undoWorktreeRecorder?: UndoWorktreeRecorder;
  undoWarningIssued?: boolean;
}

/**
 * Verbs that CREATE or adopt the soda workspace. They are the only commands
 * allowed to run before initialization, so the gate must exempt them.
 */
const ESTABLISHING_VERBS = new Set(["init", "clone", "connect"]);

/**
 * The initialization gate. A repo-scoped command requires a soda workspace that
 * an establishing verb (or `sd doctor fix`) has created. When the cwd is
 * inside a repo whose `.sd` is not initialized, fail loud with "run `sd init`"
 * and touch nothing. When the cwd is not in a repo at all, do nothing here: the
 * context builder surfaces the not-a-repo error. Runs before journal capture and
 * context build so an uninitialized repo never has `.sd` created on its behalf.
 */
export function assertInitialized(globals: SdGlobalOpts): void {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return;
  }
  if (!isWorkspaceInitialized(repoRoot)) {
    throw notInitialized(repoRoot);
  }
}

/**
 * Standardized command runner. Builds context, runs the command, formats
 * the ResultSet, writes to stdout. SodaError → exit non-zero with formatted
 * error.
 */
export async function runCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
  contextOpts: Pick<BuildContextOpts, "knownOpenedTargets" | "staleOpenedWorkspacePaths" | "ownershipRecoveryAccess"> = {},
  mode: OperationLockMode = "shared",
): Promise<void> {
  return runCommandWithContextMode(name, globals, true, fn, contextOpts, mode === "exclusive" ? "exclusive-command" : "command");
}

export async function runLiveReadCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
): Promise<void> {
  return runCommandWithContextMode(name, globals, true, fn, reviewRecoveryAccess(name), "context");
}

export async function runReadCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
): Promise<void> {
  return runCommandWithContextMode(name, globals, false, fn, reviewRecoveryAccess(name));
}

function reviewRecoveryAccess(name: string): Pick<BuildContextOpts, "ownershipRecoveryAccess"> {
  return name === "vdiff" || name === "tdiff" ? { ownershipRecoveryAccess: "inspect" } : {};
}

export async function runOwnershipCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
): Promise<void> {
  return runCommandWithContextMode(name, globals, false, (ctx) =>
    guardedMutation(ctx.workspaceDir, ctx.wtName, "changing ownership", () => fn(ctx)), {}, "command");
}

export async function runTextReadCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<string | undefined>,
): Promise<void> {
  const io = globals.host ?? productionHost;
  try {
    assertInitialized(globals);
  } catch (err) {
    return handleError(name, err, null, io);
  }
  const capture = beginJournalCapture(name, globals);
  globals.journalEventId = capture?.eventId;
  maybeWarnUndoCaptureGap(capture, io, name, capture?.undo);
  let ctx: SdContext;
  let finishBuildContext: (() => void) | undefined;
  try {
    finishBuildContext = startPerfSpan(globals.perf, "runtime:build-context");
    ctx = await buildContext({ cwd: process.cwd(), globals, mutate: false });
  } catch (err) {
    finishBuildContext?.();
    return handleError(name, err, capture, io);
  }
  finishBuildContext?.();
  if (ctx.reconcileReport.message) {
    io.err(`${ctx.reconcileReport.message}\n`);
  }

  let finishCommand: (() => void) | undefined;
  try {
    finishCommand = startPerfSpan(globals.perf, "runtime:command");
    const text = await fn(ctx);
    if (text !== undefined) {
      io.out(text);
    }
    writeJournalEnd(capture, {
      status: "ok",
      exitCode: 0,
      outputPreview: text ?? "",
      lifecycleHooks: globals.lifecycleHooks?.length ? globals.lifecycleHooks : undefined,
    }, io);
  } catch (err) {
    finishCommand?.();
    return handleError(name, err, capture, io);
  }
  finishCommand?.();
}

export async function runDiagnosticCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
  contextOpts: Pick<BuildContextOpts, "unsubmitRecoveryAccess"> = {},
  unsubmitGuardScope: "none" | "context" | "command" | "exclusive-command" = "none",
): Promise<void> {
  return runCommandWithContextMode(
    name,
    globals,
    false,
    fn,
    { refreshStaleCheckout: false, ownershipRecoveryAccess: "inspect", ...contextOpts },
    unsubmitGuardScope,
  );
}

async function runWithGuardErrors(
  name: string,
  globals: SdGlobalOpts,
  guard: (run: () => Promise<void>) => Promise<void>,
  run: () => Promise<void>,
): Promise<void> {
  let entered = false;
  try {
    await guard(async () => {
      entered = true;
      await run();
    });
  } catch (error) {
    if (entered) {
      throw error;
    }
    // A refused command must leave forensic evidence, not an undo snapshot
    // taken while the operation that owns the guard may still be mutating.
    const capture = beginJournalCapture(name, globals, { skipUndo: true });
    globals.journalEventId = capture?.eventId;
    return handleError(name, error, capture, globals.host ?? productionHost);
  }
}

function startPerfSpan(perf: SdGlobalOpts["perf"], name: string): (() => void) | undefined {
  if (!perf) {
    return undefined;
  }
  perf.startSpan(name);
  return () => perf.endSpan(name);
}

async function runCommandWithContextMode(
  name: string,
  globals: SdGlobalOpts,
  mutateContext: boolean,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
  contextOpts: Pick<
    BuildContextOpts,
    "refreshStaleCheckout" | "knownOpenedTargets" | "staleOpenedWorkspacePaths" | "unsubmitRecoveryAccess" | "ownershipRecoveryAccess"
  > = {},
  unsubmitGuardScope: "none" | "context" | "command" | "exclusive-command" = "none",
): Promise<void> {
  if (unsubmitGuardScope === "command" || unsubmitGuardScope === "exclusive-command") {
    const workspaceDir = initializedWorkspaceDir(globals);
    if (workspaceDir) {
      const mode = unsubmitGuardScope === "exclusive-command" ? "exclusive" : "shared";
      const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
      const wtName = mode === "shared"
        ? worktreeName(repoRoot)
        : undefined;
      return runWithGuardErrors(
        name,
        globals,
        (run) => withUnsubmitGuard(workspaceDir, run, mode, wtName, repoIdentity(repoRoot)),
        () => runCommandWithContextMode(name, globals, mutateContext, fn, contextOpts, "none"),
      );
    }
  }
  const io = globals.host ?? productionHost;
  try {
    assertInitialized(globals);
  } catch (err) {
    return handleError(name, err, null, io);
  }
  // FS-only product paths skip git spawn; still clear the shared empty-hooks dir
  // so LFS pollution cannot ride a zero-spawn status into the next trusted call.
  ensureDisabledGitHooksEmpty();
  const capture = beginJournalCapture(name, globals);
  globals.journalEventId = capture?.eventId;
  const undoCaptureGap = buildUndoCaptureGapMeta(capture, name);
  maybeWarnUndoCaptureGap(capture, io, name, capture?.undo);
  let ctx: SdContext;
  let finishBuildContext: (() => void) | undefined;
  try {
    finishBuildContext = startPerfSpan(globals.perf, "runtime:build-context");
    const build = () => buildContext({ cwd: process.cwd(), globals, mutate: mutateContext, ...contextOpts });
    const workspaceDir = unsubmitGuardScope === "context" ? initializedWorkspaceDir(globals) : null;
    if (workspaceDir) {
      const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
      ctx = await withUnsubmitGuard(workspaceDir, build, "shared", worktreeName(repoRoot), repoIdentity(repoRoot));
    } else {
      ctx = await build();
    }
  } catch (err) {
    finishBuildContext?.();
    return handleError(name, err, capture, io);
  }

  function initializedWorkspaceDir(globals: SdGlobalOpts): string | null {
    try {
      const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
      return isWorkspaceInitialized(repoRoot) ? repoWorkspaceDir(repoRoot) : null;
    } catch {
      return null;
    }
  }
  finishBuildContext?.();

  if (ctx.reconcileReport.message) {
    io.err(`${ctx.reconcileReport.message}\n`);
  }
 
  let finishCommand: (() => void) | undefined;
  try {
    finishCommand = startPerfSpan(globals.perf, "runtime:command");
    const rs = await fn(ctx);
    const out = await emitResult(rs, io, undoCaptureGap);
    // Capture the output only AFTER it is already on stdout, so recording never
    // delays the user-visible result. appendRecord caps it to stay space-bounded.
    writeJournalEnd(capture, {
      status: "ok",
      exitCode: 0,
      outputPreview: out,
      lifecycleHooks: globals.lifecycleHooks?.length ? globals.lifecycleHooks : undefined,
    }, io);
  } catch (err) {
    finishCommand?.();
    return handleError(name, err, capture, io);
  }
  finishCommand?.();
}

/**
 * Command runner for verbs that move HEAD or overwrite worktree bytes. Wraps the
 * command in the per-worktree carry guard and refuses atomically if an
 * interrupted carry journal is present, so a concurrent same-worktree pull cannot
 * write the journal in the gap between the gate and the mutation. Non-mutating
 * read commands stay on plain runCommand.
 */
export async function runMutatingCommand(
  name: string,
  globals: SdGlobalOpts,
  action: string,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
): Promise<void> {
  return runCommand(name, globals, (ctx) =>
    guardedMutation(ctx.workspaceDir, ctx.wtName, action, () => fn(ctx)),
  );
}

/**
 * Command runner for sidequest verbs that must NOT require a repo
 * (`list`/`path`/`abandon`/`diagnose`/`recover`/`reclaim`). Mirrors runCommand's
 * journal + formatting + error funnel, but builds a GlobalCtx (optional repo)
 * instead of a full SdContext, so the verb runs off the global registry from
 * anywhere.
 */
export async function runGlobalCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: GlobalCtx) => Promise<ResultSet | StructuredResult>,
  guardRepoRoots: (ctx: GlobalCtx) => readonly string[] = () => [],
  mode: OperationLockMode = "shared",
): Promise<void> {
  const preflightContext = buildGlobalContext({ cwd: process.cwd(), globals });
  const repoRoots = [
    ...(preflightContext.repoRoot ? [preflightContext.repoRoot] : []),
    ...guardRepoRoots(preflightContext),
  ];
  let workspaceDirs: string[] = [];
  return runWithGuardErrors(
    name,
    globals,
    (run) => {
      workspaceDirs = initializedWorkspaces(repoRoots).map(({ workspaceDir }) => workspaceDir);
      return withRepositoryUnsubmitGuards(repoRoots, run, mode);
    },
    () => runGlobalCommandUnlocked(name, globals, fn, workspaceDirs),
  );
}

export function withRepositoryUnsubmitGuards<T>(
  repoRoots: readonly string[],
  fn: () => Promise<T>,
  mode: OperationLockMode = "shared",
): Promise<T> {
  const guarded = initializedWorkspaces(repoRoots);

  const acquire = (index: number): Promise<T> => {
    const workspace = guarded[index];
    if (!workspace) {
      return fn();
    }
    return withUnsubmitGuard(workspace.workspaceDir, () => acquire(index + 1), mode, undefined, workspace.identity);
  };
  return acquire(0);
}

function initializedWorkspaces(repoRoots: readonly string[]): Array<{ identity: RepoIdentity; workspaceDir: string }> {
  const workspaces = new Map<RepoIdentity, string>();
  for (const repoRoot of repoRoots) {
    let initialized: boolean;
    try {
      initialized = isWorkspaceInitialized(repoRoot);
    } catch {
      continue;
    }
    if (initialized) {
      workspaces.set(repoIdentity(repoRoot), repoWorkspaceDir(repoRoot));
    }
  }
  return [...workspaces]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([identity, workspaceDir]) => ({ identity, workspaceDir }));
}

async function runGlobalCommandUnlocked(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: GlobalCtx) => Promise<ResultSet | StructuredResult>,
  guardedWorkspaceDirs: readonly string[],
): Promise<void> {
  const io = globals.host ?? productionHost;
  if (!ESTABLISHING_VERBS.has(name)) {
    // Establishing verbs create the workspace, so they alone run before it
    // exists. Every other global verb is gated when it runs inside a repo.
    try {
      assertInitialized(globals);
    } catch (err) {
      return handleError(name, err, null, io);
    }
  }
  const capture = beginJournalCapture(name, globals);
  globals.journalEventId = capture?.eventId;
  const undoCaptureGap = buildUndoCaptureGapMeta(capture, name);
  maybeWarnUndoCaptureGap(capture, io, name, capture?.undo);
  try {
    const ctx = buildGlobalContext({ cwd: process.cwd(), globals });
    for (const workspaceDir of guardedWorkspaceDirs) {
      assertUnsubmitRecoveryAccess(workspaceDir, "", undefined);
    }
    const rs = await fn(ctx);
    const out = await emitResult(rs, io, undoCaptureGap);
    writeJournalEnd(capture, { status: "ok", exitCode: 0, outputPreview: out }, io);
  } catch (err) {
    return handleError(name, err, capture, io);
  }
}

export function maybeWriteJournalSentinel(command: string | null | undefined, globals: SdGlobalOpts, io?: PlatformHost): void {
  if (!command || globals.journalEventId || isJournalCaptureExempt(command)) {
    return;
  }

  const sentinelEventId = newJournalEventId();
  const record: JournalSentinelRecord = {
    v: JOURNAL_SCHEMA_VERSION,
    type: "sentinel",
    ts: new Date().toISOString(),
    command,
    argv: process.argv.slice(2),
    cwd: globals.workingDir ?? process.cwd(),
    pid: process.pid,
    eventId: sentinelEventId,
    reason: "missing journal begin",
  };

  appendRecord(resolveJournalSinkDir(globals), record);
  io?.err(`soda: warning: missing journal begin/sentinel forensics for command=${command} event evidence=${sentinelEventId}\n`);
}

function resolveJournalSinkDir(globals: SdGlobalOpts): string {
  const homeDir = (globals.host ?? productionHost).homeDir();
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    const workspaceDir = repoWorkspaceDir(repoRoot);
    if (!fs.existsSync(workspaceDir)) {
      return profileJournalDir(homeDir);
    }
    ensureSdExcluded(repoRoot);
    return journalDir(workspaceDir);
  } catch {
    return profileJournalDir(homeDir);
  }
}

export function beginJournalCapture(
  name: string,
  globals: SdGlobalOpts,
  opts: { force?: boolean; skipUndo?: boolean } = {},
): JournalCapture | null {
  if (!opts.force && isJournalCaptureExempt(name)) {
    return null;
  }
  const startedAtMs = Date.now();
  try {
    let dir: string;
    let worktree: string | null = null;
    let repoRoot: string | null = null;
    try {
      repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    } catch {
      repoRoot = null;
    }
    if (repoRoot && fs.existsSync(repoWorkspaceDir(repoRoot))) {
      const workspaceDir = repoWorkspaceDir(repoRoot);
      ensureSdExcluded(repoRoot);
      dir = journalDir(workspaceDir);
      try {
        worktree = worktreeName(repoRoot);
      } catch {
        worktree = null;
      }
      const recovery = readRecoveryMeta(repoRoot, workspaceDir, worktree);
      const eventId = newJournalEventId();
      const homeDir = (globals.host ?? productionHost).homeDir();
      const undo: UndoCaptureHandle = !opts.skipUndo && repoRoot && workspaceDir && worktree && homeDir
        ? beginUndoCapture(
          { repoRoot, workspaceDir, wtName: worktree, homeDir },
          name,
          process.argv.slice(2),
          eventId,
        )
        : { eligible: false, reason: opts.skipUndo ? "command guard refused before execution" : "no worktree context" };
      const undoWorktreeRecorder = worktree && undo.eligible
        ? createUndoWorktreeRecorder({ repoRoot, workspaceDir, wtName: worktree, homeDir }, eventId, name)
        : undefined;
      globals.undoWorktreeRecorder = undoWorktreeRecorder;
      // This write must happen before context build. A hang there needs a durable
      // begin without a matching end, and any capture failure must stay invisible.
      const begin: JournalBeginRecord = {
        v: JOURNAL_SCHEMA_VERSION,
        type: "begin",
        eventId,
        ts: new Date().toISOString(),
        command: name,
        argv: process.argv.slice(2),
        cwd: globals.workingDir ?? process.cwd(),
        worktree,
        pid: process.pid,
        recovery,
        undo: toUndoRecordMeta(undo, name, eventId),
      };
      appendRecord(dir, begin);
      return {
        dir,
        eventId,
        startedAtMs,
        command: name,
        argv: process.argv.slice(2),
        worktree,
        repoRoot,
        workspaceDir,
        homeDir,
        recovery,
        undo,
        undoWorktreeRecorder,
      };
    } else {
      // No repo to anchor to. Global verbs record into the profile journal.
      dir = profileJournalDir((globals.host ?? productionHost).homeDir());
    }
    const eventId = newJournalEventId();
    const homeDir = (globals.host ?? productionHost).homeDir();
    const undo: UndoCaptureHandle = { eligible: false, reason: "no worktree context" };
    // This write must happen before context build. A hang there needs a durable
    // begin without a matching end, and any capture failure must stay invisible.
    const begin: JournalBeginRecord = {
      v: JOURNAL_SCHEMA_VERSION,
      type: "begin",
      eventId,
      ts: new Date().toISOString(),
      command: name,
      argv: process.argv.slice(2),
      cwd: globals.workingDir ?? process.cwd(),
      worktree,
      pid: process.pid,
      undo: toUndoRecordMeta(undo, name, eventId),
    };
    appendRecord(dir, begin);
    return {
      dir,
      eventId,
      startedAtMs,
      command: name,
      argv: process.argv.slice(2),
      worktree,
      homeDir,
      undo,
    };
  } catch {
    return null;
  }
}

export const beginBlackboxCapture = beginJournalCapture;

/**
 * Renders a command result straight to stdout in bounded chunks and returns the
 * journal preview prefix. Waiting for the sink between chunks is what makes this
 * cheaper than one big string: without it the fragments simply move from the
 * envelope into the stdout write queue and nothing is saved. The preview stops
 * at the journal's own cap, so the envelope for a huge worktree is never
 * retained whole just to record 32KB of it.
 */
async function emitResult(
  rs: ResultSet | StructuredResult,
  io: PlatformHost,
  meta?: SuccessEnvelopeMeta["undoCaptureGap"],
): Promise<string> {
  let preview = "";
  for (const fragment of resultOrStructuredFragments(rs, meta ? { undoCaptureGap: meta } : undefined)) {
    if (preview.length < OUTPUT_PREVIEW_CAP_BYTES) {
      preview += fragment;
    }
    io.out(fragment);
    const saturated = io.outBackpressure?.();
    if (saturated) {
      await saturated;
    }
  }
  return preview;
}

export function writeJournalEnd(
  capture: JournalCapture | null,
  end: Pick<JournalEndRecord, "status" | "exitCode" | "errorMessage" | "error" | "outputPreview" | "lifecycleHooks">,
  io?: PlatformHost,
): void {
  if (capture === null) {
    return;
  }
  try {
    const outcome = finishUndo(capture, end.status);
    const recovery = readEndRecovery(capture);
    maybeWarnUndoCaptureGap(capture, io, capture.command, outcome ?? capture.undo);
    appendRecord(capture.dir, {
      v: JOURNAL_SCHEMA_VERSION,
      type: "end",
      eventId: capture.eventId,
      ts: new Date().toISOString(),
      status: end.status,
      exitCode: end.exitCode,
      durationMs: Date.now() - capture.startedAtMs,
      errorMessage: end.errorMessage,
      error: end.error,
      outputPreview: end.outputPreview,
      lifecycleHooks: end.lifecycleHooks,
      recovery,
      undo: toUndoRecordMeta(outcome ?? capture.undo, capture.command, capture.eventId),
    });
  } catch {
    // Capture is local forensic data only. Command behavior wins over recording.
  }

  function finishUndo(capture: JournalCapture, status: "ok" | "error") {
    if (!capture.repoRoot || !capture.workspaceDir || !capture.worktree) {
      return undefined;
    }
    return finishUndoCapture(
      { repoRoot: capture.repoRoot, workspaceDir: capture.workspaceDir, wtName: capture.worktree, homeDir: capture.homeDir },
      capture.eventId,
      capture.command,
      capture.argv,
      capture.worktree,
      status,
      capture.undo,
      capture.undoWorktreeRecorder?.entries() ?? [],
      {
        rewritten: capture.undoWorktreeRecorder?.settled() ?? false,
        failure: capture.undoWorktreeRecorder?.failure(),
      },
    );
  }
}

function readEndRecovery(capture: JournalCapture): JournalEndRecord["recovery"] {
  if (capture.repoRoot && capture.workspaceDir) {
    return readRecoveryMeta(capture.repoRoot, capture.workspaceDir, capture.worktree);
  }
  return capture.recovery;
}

export const writeBlackboxEnd = writeJournalEnd;

function toUndoRecordMeta(
  undo: { eligible: boolean; reason?: string; before?: { rel?: string; stateHash?: string }; snapshot?: { rel?: string; stateHash?: string } } | undefined,
  command: string,
  eventId: string,
): JournalBeginRecord["undo"] | undefined {
  if (!undo) {
    return undefined;
  }
  const snapshot = undo.snapshot ?? undo.before;
  if (undo.eligible) {
    return {
      eligible: true,
      reason: undo.reason,
      snapshot: snapshot?.rel,
      stateHash: snapshot?.stateHash,
      command,
      eventId,
    };
  }
  return {
    eligible: false,
    reason: undo.reason ?? "snapshot unavailable",
    command,
    eventId,
  };
}

function maybeWarnUndoCaptureGap(
  capture: JournalCapture | null,
  io: PlatformHost | undefined,
  command: string,
  undo: { eligible: boolean; reason?: string } | undefined,
): void {
  if (!capture || capture.undoWarningIssued || !io || !undo) {
    return;
  }
  if (undo.eligible) {
    if (!undo.reason) {
      return;
    }
    capture.undoWarningIssued = true;
    io.err(`soda: warning: undo retention cleanup for command=${command} eventId=${capture.eventId} reason=${undo.reason}\n`);
    return;
  }
  if (!shouldWarnForUndoCaptureGap(command, undo.reason, capture.argv)) {
    return;
  }
  capture.undoWarningIssued = true;
  const reason = undo.reason?.trim() || "undo snapshot capture failed";
  io.err(`soda: warning: undo forensic evidence for command=${command} eventId=${capture.eventId} reason=${reason}\n`);
}

function shouldWarnForUndoCaptureGap(
  command: string,
  reason?: string,
  argv: readonly string[] = [],
): boolean {
  if (!reason) {
    return false;
  }
  if (isUndoCaptureIntentionallySkipped(command, argv)) {
    return false;
  }
  const normalizedReason = reason.toLowerCase();
  if (command === "undo" || command === "redo" || command === "sidequest") {
    return false;
  }
  if (
    normalizedReason.includes("no worktree context")
    || normalizedReason.includes("captured after context build")
    || normalizedReason.includes("no-op")
    || normalizedReason.includes("no change")
    || normalizedReason.includes("no changes")
    || normalizedReason.includes("did not change")
    || normalizedReason.includes("non-undoable")
    || normalizedReason.includes("stream inspection")
    || (command === "opened" && (
      normalizedReason.includes("manages the undo stack directly")
      || normalizedReason.includes("manage the undo stack directly")
    ))
  ) {
    return false;
  }
  return true;
}

function buildUndoCaptureGapMeta(
  capture: JournalCapture | null,
  command: string,
): SuccessEnvelopeMeta["undoCaptureGap"] | undefined {
  if (!capture?.undo || capture.undo.eligible) {
    return undefined;
  }
  const reason = capture.undo.reason ?? "snapshot unavailable";
  if (!shouldWarnForUndoCaptureGap(command, reason, capture.argv)) {
    return undefined;
  }
  return { command, eventId: capture.eventId, reason };
}

function readRecoveryMeta(repoRoot: string, workspaceDir: string, worktree: string | null): JournalBeginRecord["recovery"] {
  try {
    const head = readHeadDirect(repoRoot);
    let stream: string | undefined;
    if (worktree) {
      try {
        stream = currentStream(readStreams(workspaceDir), worktree);
      } catch {
        stream = undefined;
      }
    }
    return {
      repoRoot,
      workspaceDir,
      stream,
      sidequest: stream && stream !== DEFAULT_STREAM ? stream : undefined,
      head: head.sha ?? undefined,
      ref: head.ref,
    };
  } catch {
    return { repoRoot, workspaceDir };
  }
}

function handleError<TUnparsed>(name: string, err: TUnparsed, capture: JournalCapture | null, io: PlatformHost): void {
  if (err instanceof SodaError) {
    io.out(formatErrorJson(name, err));
    writeJournalEnd(capture, {
      status: "error",
      exitCode: err.exitCode,
      errorMessage: err.message,
      error: journalErrorMeta(err),
    }, io);
    io.exit(err.exitCode);
    return;
  }
  const msg = err instanceof Error ? err.message : String(err);
  io.err(`soda: internal error: ${msg}\n`);
  writeJournalEnd(capture, {
    status: "error",
    exitCode: 2,
    errorMessage: msg,
    error: journalErrorMeta(err),
  }, io);
  io.exit(2);
}

function journalErrorMeta<TUnparsed>(err: TUnparsed): JournalEndRecord["error"] | undefined {
  if (!(err instanceof Error)) {
    return undefined;
  }
  const code = (/* SAFETY: asserted as { code?: unknown }. */ err as { code?: unknown }).code;
  return {
    name: err.name || "Error",
    code: isRuntimeString(code) ? code : undefined,
    stack: err.stack,
  };
}

/**
 * Resolve a file argument (which may be a depot path, workspace-relative,
 * absolute, or contain wildcards) to a list of workspace absolute paths.
 *
 * Only literal paths today; no wildcards. Wildcard expansion
 * (//depot/..., `dir/...`, `*.cpp`) is a planned follow-up.
 */
export function resolveFileArg(arg: string, ctx: SdContext): string {
  if (arg.startsWith(DEPOT_PREFIX)) {
    return depotToWorkspace(arg, ctx.repoRoot);
  }
  if (path.isAbsolute(arg)) {
    return arg;
  }
  return path.resolve(ctx.globals.workingDir ?? process.cwd(), arg);
}

export function toDepotPath(absPath: string, ctx: SdContext): string {
  return workspaceToDepot(absPath, ctx.repoRoot);
}

export function repoRelative(absPath: string, ctx: SdContext): string {
  return path.relative(ctx.repoRoot, absPath).split("\\").join("/");
}

export function fileExists(p: string): boolean {
  try {
    return fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

export function assertNotSymlink(p: string, displayPath: string): void {
  let stat: import("node:fs").Stats;
  try {
    stat = fs.lstatSync(p);
  } catch {
    return;
  }
  if (stat.isSymbolicLink()) {
    throw new SodaError({
      sdMessage: `${displayPath} - symbolic links are not supported.`,
      hint: "Use git directly for symlink changes.",
    });
  }
}
