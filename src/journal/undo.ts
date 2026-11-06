import crypto from "node:crypto";
import { fs } from "../platform/hostFs.js";
import { atomicWriteFileSync } from "../platform/atomicWrite.js";
import path from "node:path";
import { readHeadDirect, mainGitDir } from "../git/head.js";
import { pal } from "../git/pal.js";
import { readGlobalSidequests, mutateGlobalSidequests } from "../workspace/globalSidequests.js";
import { assertNoOwnershipTransition, parsePendingV3, readPending, resetPendingOwnershipToV3 } from "../workspace/pending.js";
import { parseCarryJournalV2 } from "../workspace/carryJournal.js";
import { readStreams } from "../workspace/streams.js";
import { findPersistentStoreDescriptorForPath } from "../workspace/persistentStores.js";
import { SodaError } from "../errors.js";
import { journalDir } from "./paths.js";
import { repoWorkspaceDir } from "../workspace/paths.js";
import { READ_ONLY_COMMANDS } from "./readOnlyCommands.js";
import { tryWithUndoWriterLease, withUndoWriterLease, withUndoWriterLeaseAsync } from "../workspace/undoBarrier.js";
import { ConfigResolver } from "../config/resolver.js";
import { undoRetentionFromConfig, type UndoRetention } from "../config/undoRetention.js";
import type { UndoWorktreeRecorder } from "../domain/types.js";
import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";

const INDEX_VERSION = 1 as const;
const SNAPSHOT_VERSION = 1 as const;
const MANIFEST = "manifest.json";
const SIDEQUESTS = "sidequests.json";
const WORKSPACE_PREFIX = "workspace/";
const WORKTREE_PREFIX = "worktree/";
const SNAPSHOT_PREFIX = "undo/snapshots";
const HISTORY_PATH = "undo/history.json";
const NON_UNDOABLE_COMMANDS = new Map([
  ["undo", "undo manages the undo stack directly"],
  ["redo", "redo manages the undo stack directly"],
  ["unsubmit", "unsubmit is a recovery history rewrite with its own durable transaction and recovery ref"],
  ["opened", "opened manages the undo stack directly"],
  ["vdiff", "vdiff is a non-undoable visual inspection surface"],
  ["sidequest", "sidequest worktree orchestration is a separate lifecycle workflow"],
  ...READ_ONLY_COMMANDS.map((command) => [command, `${command} is a non-undoable read-only command`] as const),
]);

// Workspace entries that are not undoable changelist state. Capture skips them
// so their presence never perturbs the snapshot hash, and restore preserves
// them so an undo or redo never destroys repo identity, the init descriptor,
// the interlock install, transient locks, derived state, or undo bookkeeping.
// The two sides must agree: an entry the snapshot omits but restore wipes would
// be lost forever after the first undo or redo.
const NON_UNDOABLE_WORKSPACE_ENTRIES = new Set([
  "journal",
  "carry-guard",
  "unsubmit-guard",
  "git-hooks",
  "vdiff",
  "meta.json",
  "repo-id",
  ".lock",
  "state.json",
]);

function isStreamCompactArgv(argv: readonly string[]): boolean {
  // Compact is flag-only (`-c` / `--compact`) so the stream name slot stays free.
  return argv.includes("-c") || argv.includes("--compact");
}

export function isUndoCaptureIntentionallySkipped(command: string, argv: readonly string[] = []): boolean {
  // `sd stream compact` shares the stream verb with reversible switches. Compact is a
  // recovery rewrite with its own recovery ref and must not enter undo.
  if (command === "stream" && isStreamCompactArgv(argv)) {
    return true;
  }
  return NON_UNDOABLE_COMMANDS.has(command);
}

// Submit does not rewrite worktree bytes. Revert reports the exact paths it can
// rewrite through UndoWorktreeRecorder. Both can start from durable workspace
// state instead of copying the user's whole pending corpus.
function capturesDurableWorkspaceOnly(command: string | undefined): boolean {
  return command === "submit" || command === "revert";
}

function nonUndoableCommandReason(command: string, argv: readonly string[] = []): string {
  if (command === "stream" && isStreamCompactArgv(argv)) {
    return "stream compact/--compact is a recovery history rewrite with its own recovery ref";
  }
  return NON_UNDOABLE_COMMANDS.get(command) ?? `${command} is non-undoable`;
}

function isNoopStreamInspection(command: string, beforeStateInfo: string | undefined, ctx: SnapshotContext): boolean {
  return command === "stream" && beforeStateInfo !== undefined && beforeStateInfo === snapshotStateInfo(ctx);
}

function cleanupEventSnapshots(ctx: SnapshotContext, eventId: string): void {
  const snapshotRoot = path.join(journalDir(ctx.workspaceDir), SNAPSHOT_PREFIX);
  fs.rmSync(path.join(snapshotRoot, `${eventId}-before`), { recursive: true, force: true });
  fs.rmSync(path.join(snapshotRoot, `${eventId}-after`), { recursive: true, force: true });
  fs.rmSync(path.join(snapshotRoot, `${eventId}-current`), { recursive: true, force: true });
}

export interface UndoCaptureHandle {
  eligible: boolean;
  reason?: string;
  before?: UndoSnapshotRef;
  stateInfo?: string;
  semanticFingerprint?: string;
}

export interface UndoCaptureOutcome {
  eligible: boolean;
  reason?: string;
  snapshot?: UndoSnapshotRef;
}

export interface UndoSnapshotRef {
  file: string;
  rel: string;
  stateHash: string;
}

export interface UndoOperation {
  eventId: string;
  command: string;
  argv: string[];
  worktree: string | null;
  status: "ok" | "error";
  recordedAt: string;
  before: UndoSnapshotRef;
  after: UndoSnapshotRef;
  /**
   * Tracked worktree paths this operation overwrote outside any changelist,
   * relative to the worktree root. The move guard folds their live bytes into
   * the current-state hash so a rewind stays undoable and redoable even though
   * such paths never enter the pending-file view.
   */
  worktreeExtra?: string[];
  /**
   * Workspace drift that was set aside so this move could run despite the state
   * guard. `sd undo` captures it automatically whenever the workspace has moved
   * on, and `sd redo` restores it, so the drift is part of the round trip rather
   * than a casualty of it. The snapshot is reachable history: hygiene must not
   * reclaim it and retention must count its bytes.
   */
  stash?: UndoSnapshotRef;
}

/**
 * A stash whose owning redo entry has been discarded.
 *
 * Recording any new operation clears the redo stack, which would otherwise take
 * the user's set-aside drift with it. That drift is uncommitted work, so it
 * outlives the redo entry and is retained here under its own bound until the
 * user has had a chance to recover it.
 */
export interface UndoStashEntry {
  eventId: string;
  command: string;
  recordedAt: string;
  discardedAt: string;
  stash: UndoSnapshotRef;
}

export interface UndoHistoryMoveOutcome extends UndoOperation {
  cleanupReason?: string;
  /** Set on a dry run that would have had to set workspace drift aside. */
  wouldStashDrift?: boolean;
}

export interface UndoHistory {
  version: typeof INDEX_VERSION;
  undo: UndoOperation[];
  redo: UndoOperation[];
  /** Drift from undos whose redo entry has since been discarded. */
  stashes?: UndoStashEntry[];
}

export interface UndoHygieneScanOptions {
  nowMs?: number;
  graceMs?: number;
  onProgress?: (update: UndoHygieneProgress) => void;
}

export interface UndoHygieneProgress {
  phase: "scan" | "cleanup";
  current: number;
  total: number;
}

export interface UndoHygieneScan {
  graceMs: number;
  orphanSnapshotDirs: number;
  pendingOrphanSnapshotDirs: number;
  staleTempFiles: number;
  pendingTempFiles: number;
}

export interface UndoHygieneReclaim {
  acquired: boolean;
  scan: UndoHygieneScan;
  removedObjects: number;
  reclaimedBytes: number;
  errors: string[];
}

interface UndoHygieneCandidate {
  path: string;
  kind: "snapshot-dir" | "temp-file";
}

interface SnapshotContext {
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
  homeDir: string;
}

interface SnapshotManifest {
  kind: "soda-undo-snapshot";
  version: typeof SNAPSHOT_VERSION;
  createdAt: string;
  repoRoot: string;
  worktree: string;
  head: string | null;
  ref: string | null;
  stateHash: string;
  workspaceFiles: number;
  worktreeFiles: number;
  sidequests: number;
}

interface SnapshotEntry {
  name: string;
  sourcePath: string;
  restoreOnly?: boolean;
}

interface SnapshotWriteOptions {
  restoreOnlyWorktreePayload?: boolean;
  restoreOnlyWorktreeRels?: string[];
}

export function beginUndoCapture(ctx: SnapshotContext, command: string, argv: string[], eventId: string): UndoCaptureHandle {
  if (isUndoCaptureIntentionallySkipped(command, argv)) {
    return { eligible: false, reason: nonUndoableCommandReason(command, argv) };
  }
  try {
    const before = writeUndoSnapshot(ctx, eventId, "before", [], command);
    return {
      eligible: true,
      before,
      stateInfo: snapshotStateInfo(ctx),
      semanticFingerprint: semanticFingerprint(ctx, command),
    };
  } catch (err) {
    cleanupEventSnapshots(ctx, eventId);
    return { eligible: false, reason: err instanceof Error ? err.message : String(err) };
  }
}

export function finishUndoCapture(
  ctx: SnapshotContext,
  eventId: string,
  command: string,
  argv: string[],
  worktree: string | null,
  status: "ok" | "error",
  handle: UndoCaptureHandle | undefined,
  extraWorktreeRels: string[] = [],
  settle: { rewritten: boolean; failure?: string } = { rewritten: false },
): UndoCaptureOutcome {
  if (isUndoCaptureIntentionallySkipped(command, argv)) {
    return { eligible: false, reason: nonUndoableCommandReason(command, argv) };
  }
  if (!handle?.eligible || !handle.before) {
    return { eligible: false, reason: handle?.reason ?? "undo capture was not started" };
  }
  try {
    // Settling the before snapshot failed partway, so it may no longer describe
    // any state the repo was ever in. Recording an entry against it could make a
    // later undo write those bytes over the user's work, which is worse than
    // having no undo entry at all.
    if (settle.failure !== undefined) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: settle.failure };
    }
    // Every no-change exit below runs BEFORE the after image is written. A
    // command that changed nothing must not pay a full snapshot write and a
    // recursive delete to discover that, and the checks need only the live
    // workspace, never the copied bytes.
    if (isNoopStreamInspection(command, handle.stateInfo, ctx)) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "read-only no-op stream inspection" };
    }
    // A command that overwrites tracked bytes outside any changelist leaves the
    // pending-file view untouched, so the semantic fingerprint cannot see it.
    // The fingerprint is also a begin-time value, so it predates the settling
    // that context build performs. Skip that short-circuit in both cases and let
    // the byte-level state hash below be the sole authority on whether state
    // moved.
    if (
      extraWorktreeRels.length === 0
      && !settle.rewritten
      && handle.semanticFingerprint === semanticFingerprint(ctx, command)
    ) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "no undo record because semantic state did not change" };
    }
    // handle.before records the begin-time hash. Settling rewrote the snapshot
    // afterwards, so re-derive the hash from what is actually on disk or the
    // guard below would compare against a state that no longer exists.
    const before = extraWorktreeRels.length > 0 || settle.rewritten
      ? rehashBeforeSnapshot(ctx, eventId, handle.stateInfo)
      : handle.before;
    if (computeCurrentStateHash(ctx, extraWorktreeRels, command) === before.stateHash) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "no undo record because state did not change" };
    }
    const restoreOnlyWorktreeRels = command === "submit" && status === "ok"
      ? pendingWorktreeRelsFromSnapshot(ctx, before.file)
      : undefined;
    const after = writeUndoSnapshot(
      ctx,
      eventId,
      "after",
      extraWorktreeRels,
      command,
      {
        restoreOnlyWorktreePayload: command === "submit" && status === "ok",
        restoreOnlyWorktreeRels,
      },
    );
    // The pre-write hash reads live sources while the snapshot hash reads the
    // copied bytes. A source that vanishes between the two is skipped by the
    // copy, so re-check against what was actually captured before recording.
    if (after.stateHash === before.stateHash) {
      cleanupEventSnapshots(ctx, eventId);
      return { eligible: false, reason: "no undo record because state did not change" };
    }
    const retention = resolveUndoRetention(ctx);
    let cleanupReason: string | undefined;
    withUndoWriterLease(ctx.workspaceDir, () => {
      const history = readUndoHistory(ctx.workspaceDir);
      discardRedoRetainingStashes(ctx, history, retention);
      type HistoryEntryValueContract = {
        eventId: string;
        command: string;
        argv: string[];
        worktree: string | null;
        status: UndoOperation["status"];
        recordedAt: string;
        before: UndoSnapshotRef;
        after: UndoSnapshotRef;
        worktreeExtra?: string[];
      };
const historyEntry: HistoryEntryValueContract = {
        eventId,
        command,
        argv,
        worktree,
        status,
        recordedAt: new Date().toISOString(),
        before,
        after,
      };
      if (extraWorktreeRels.length > 0) {
        historyEntry.worktreeExtra = [...extraWorktreeRels];
      }
      cleanupReason = enterUndoHistory(ctx, history, historyEntry, retention);
    });
    type ResultValueContract = { eligible: true; snapshot: UndoSnapshotRef; reason?: string };
const result: ResultValueContract = { eligible: true, snapshot: after };
    if (cleanupReason) {
      result.reason = cleanupReason;
    }
    return result;
  } catch (err) {
    cleanupEventSnapshots(ctx, eventId);
    return { eligible: false, reason: err instanceof Error ? err.message : String(err) };
  }
}

export function undoHistoryPath(workspaceDir: string): string {
  return path.join(journalDir(workspaceDir), HISTORY_PATH);
}

export function readUndoHistory(workspaceDir: string): UndoHistory {
  const p = undoHistoryPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return emptyHistory();
  }
  const parsed = /* SAFETY: asserted as UndoHistory. */ JSON.parse(fs.readFileSync(p, "utf8")) as UndoHistory;
  if (parsed.version !== INDEX_VERSION) {
    throw new SodaError({ sdMessage: `soda: undo history version ${parsed.version} is not supported.` });
  }
  return parsed;
}

export function scanUndoHygiene(
  workspaceDir: string,
  options: UndoHygieneScanOptions = {},
): UndoHygieneScan {
  return inspectUndoHygiene(workspaceDir, options).scan;
}

export function reclaimUndoHygiene(
  workspaceDir: string,
  options: UndoHygieneScanOptions = {},
): UndoHygieneReclaim {
  const attempt = tryWithUndoWriterLease(workspaceDir, () => {
    const inspection = inspectUndoHygiene(workspaceDir, options);
    let removedObjects = 0;
    let reclaimedBytes = 0;
    const errors: string[] = [];
    // Cleanup is never time-bounded. Every grace-expired unreachable candidate
    // the scan found is removed in this one pass so sd doctor fix always
    // converges instead of leaving residue for the next run.
    const pump = makeUndoProgress(options.onProgress, "cleanup", inspection.candidates.length);
    let processed = 0;
    for (const candidate of inspection.candidates) {
      try {
        // Bytes are tallied here, at deletion time, not during the scan.
        // A pre-delete measureTree plus rmSync walked nested .sd copies twice
        // and stalled sd doctor fix for hours on one snapshot-dir candidate.
        const bytes =
          candidate.kind === "snapshot-dir" ? removeTreeAndCount(candidate.path) : fileByteSize(candidate.path);
        if (candidate.kind !== "snapshot-dir") {
          fs.rmSync(candidate.path, { force: true });
        }
        removedObjects += 1;
        reclaimedBytes += bytes;
      } catch (err) {
        errors.push(`${candidate.path}: ${err instanceof Error ? err.message : String(err)}`);
      }
      processed += 1;
      pump(processed);
    }
    pump(processed, true);
    return {
      acquired: true,
      scan: inspection.scan,
      removedObjects,
      reclaimedBytes,
      errors,
    } satisfies UndoHygieneReclaim;
  });
  if (attempt.acquired) {
    return attempt.value;
  }
  return {
    acquired: false,
    scan: scanUndoHygiene(workspaceDir, options),
    removedObjects: 0,
    reclaimedBytes: 0,
    errors: [],
  };
}

type InspectUndoHygieneResultContract = { scan: UndoHygieneScan; candidates: UndoHygieneCandidate[] };
function inspectUndoHygiene(
  workspaceDir: string,
  options: UndoHygieneScanOptions,
): InspectUndoHygieneResultContract {
  const nowMs = options.nowMs ?? Date.now();
  const graceMs = options.graceMs ?? 5 * 60_000;
  if (![nowMs, graceMs].every((value) => Number.isFinite(value) && value >= 0)) {
    throw new Error("undo hygiene nowMs and graceMs must be finite non-negative numbers");
  }

  const result: UndoHygieneScan = {
    graceMs,
    orphanSnapshotDirs: 0,
    pendingOrphanSnapshotDirs: 0,
    staleTempFiles: 0,
    pendingTempFiles: 0,
  };
  const candidates: UndoHygieneCandidate[] = [];
  const history = readUndoHistory(workspaceDir);
  const reachable = new Set<string>();
  for (const operation of [...history.undo, ...history.redo]) {
    reachable.add(path.basename(operation.before.rel));
    reachable.add(path.basename(operation.after.rel));
    // A stash holds workspace drift the user was told would be recoverable, so
    // it is reachable history and must never be reclaimed as an orphan.
    if (operation.stash) {
      reachable.add(path.basename(operation.stash.rel));
    }
  }
  // Drift outlives the redo entry it rode in on, so retained stashes are
  // reachable too until their own bound evicts them.
  for (const entry of history.stashes ?? []) {
    reachable.add(path.basename(entry.stash.rel));
  }
  const undoDir = path.dirname(undoHistoryPath(workspaceDir));
  const snapshotRoot = path.join(undoDir, "snapshots");

  const snapshotEntries = fs.existsSync(snapshotRoot)
    ? fs.readdirSync(snapshotRoot, { withFileTypes: true })
    : [];
  const undoEntries = fs.existsSync(undoDir) ? fs.readdirSync(undoDir, { withFileTypes: true }) : [];
  const pump = makeUndoProgress(options.onProgress, "scan", snapshotEntries.length + undoEntries.length);
  let scanned = 0;

  for (const entry of snapshotEntries) {
    scanned += 1;
    pump(scanned);
    if (!entry.isDirectory() || reachable.has(entry.name)) {
      continue;
    }
    const snapshotPath = path.join(snapshotRoot, entry.name);
    const createdAtMs = snapshotCreatedAtMs(snapshotPath);
    if (nowMs - createdAtMs < graceMs) {
      result.pendingOrphanSnapshotDirs += 1;
      continue;
    }
    result.orphanSnapshotDirs += 1;
    candidates.push({ path: snapshotPath, kind: "snapshot-dir" });
  }

  for (const entry of undoEntries) {
    scanned += 1;
    pump(scanned);
    const match = /^history\.json\.tmp\.\d+\.(\d+)$/.exec(entry.name);
    if (!entry.isFile() || !match) {
      continue;
    }
    const tempPath = path.join(undoDir, entry.name);
    const createdAtMs = Number(match[1]);
    if (nowMs - createdAtMs < graceMs) {
      result.pendingTempFiles += 1;
      continue;
    }
    result.staleTempFiles += 1;
    candidates.push({ path: tempPath, kind: "temp-file" });
  }
  pump(scanned, true);

  return { scan: result, candidates };
}

export async function undoLast(
  ctx: SnapshotContext,
  eventId: string,
  dryRun = false,
): Promise<UndoHistoryMoveOutcome> {
  return moveHistoryEntry(ctx, "undo", eventId, dryRun);
}

export async function redoLast(
  ctx: SnapshotContext,
  eventId: string,
  dryRun = false,
): Promise<UndoHistoryMoveOutcome> {
  return moveHistoryEntry(ctx, "redo", eventId, dryRun);
}

/**
 * Move one entry between the undo and redo stacks.
 *
 * The state guard and the strict-LIFO guard are independent. Satisfying the
 * state guard by hand requires a mutating command, and every mutating command
 * appends a new stack top, which then violates the LIFO guard. That pair is
 * jointly unsatisfiable, so a user who dirties the tree after an operation could
 * never reach it again. The cleanup is therefore folded INTO this move: drift is
 * captured to a stash the operation keeps a reference to, the deterministic
 * restore runs, and exactly one entry moves. No intervening entry is ever
 * created, so strict LIFO is untouched.
 *
 * Only the state guard is relaxed, and it is safe to relax because the move is
 * reversible. Restoring the stash returns the workspace to the exact state it
 * held before the move, drift included, so nothing the guard was protecting is
 * lost. That is why this needs no confirmation flag: it is an undo, not a
 * discard.
 */
async function moveHistoryEntry(
  ctx: SnapshotContext,
  direction: "undo" | "redo",
  eventId: string,
  dryRun = false,
): Promise<UndoHistoryMoveOutcome> {
  if (!eventId) {
    throw new SodaError({ sdMessage: `soda: ${direction} requires an eventId positional argument.` });
  }

  if (dryRun) {
    const prepared = prepareHistoryMove(ctx, direction, eventId);
    return prepared.drift ? { ...prepared.op, wouldStashDrift: true } : prepared.op;
  }
  return withUndoWriterLeaseAsync(ctx.workspaceDir, async () => {
    assertNoOwnershipTransition(readPending(ctx.workspaceDir, ctx.wtName));
    const { history, from, to, op, target, drift } = prepareHistoryMove(ctx, direction, eventId);
    const existingSource = direction === "redo" && op.stash ? op.stash.file : target.file;
    prepareSnapshotWorkspace(ctx, existingSource);
    if (drift && op.stash && op.stash.file !== existingSource) {
      prepareSnapshotWorkspace(ctx, op.stash.file);
    }
    const worktreeOverlay = direction === "undo" && op.command === "submit" ? op.after.file : undefined;
    if (worktreeOverlay !== undefined) {
      prepareSnapshotWorkspace(ctx, worktreeOverlay);
    }
    // Capture before restoring. This step only reads the worktree and writes
    // into the journal, so a failure here aborts with the tree untouched.
    if (drift) {
      op.stash = writeUndoSnapshot(ctx, op.eventId, "current");
    }
    // A stash IS the exact state this operation was moved away from, drift and
    // all, so redoing restores it rather than the operation's own after image.
    // That makes the pair a true round trip: whatever the workspace held before
    // the undo is what comes back. Restoring the after image instead would
    // silently drop the drift the undo set aside.
    const restoreFrom = direction === "redo" && op.stash ? op.stash.file : target.file;
    const consumed = direction === "redo" ? op.stash : undefined;
    // A drift stash is a full-workspace image and must be restored as such.
    // Scope only the revert operation's own before/after snapshots.
    const worktreeScope = op.command === "revert" && !consumed ? op.worktreeExtra : undefined;
    await restoreUndoSnapshot(ctx, restoreFrom, worktreeOverlay, worktreeScope);
    if (consumed) {
      // The drift is back in the workspace, so the copy is no longer the only
      // record of it. Undoing again will re-capture whatever is there then.
      delete op.stash;
    }
    from.pop();
    if (direction === "redo") {
      const cleanupReason = enterUndoHistory(ctx, history, op);
      if (consumed) {
        fs.rmSync(consumed.file, { recursive: true, force: true });
      }
      return cleanupReason ? { ...op, cleanupReason, stash: consumed } : { ...op, stash: consumed };
    }
    to.push(op);
    writeUndoHistory(ctx.workspaceDir, history);
    return op;
  });
}

type PrepareHistoryMoveResultContract = {
  history: UndoHistory;
  from: UndoOperation[];
  to: UndoOperation[];
  op: UndoOperation;
  target: UndoSnapshotRef;
  drift: boolean;
};
function prepareHistoryMove(
  ctx: SnapshotContext,
  direction: "undo" | "redo",
  eventId: string,
): PrepareHistoryMoveResultContract {
  const history = readUndoHistory(ctx.workspaceDir);
  const from = direction === "undo" ? history.undo : history.redo;
  const to = direction === "undo" ? history.redo : history.undo;
  const op = from.at(-1);
  if (!op) {
    throw new SodaError({ sdMessage: `soda: nothing to ${direction}.` });
  }
  // The LIFO guard is never relaxed. Reaching past the stack top would leave
  // entries whose recorded before-state no longer describes anything.
  if (op.eventId !== eventId) {
    throw new SodaError({
      sdMessage: `soda: event id ${JSON.stringify(eventId)} does not match the next ${direction}able event ${JSON.stringify(op.eventId)}.`,
    });
  }
  const expected = direction === "undo" ? op.after : op.before;
  const target = direction === "undo" ? op.before : op.after;
  const currentHash = computeCurrentStateHash(ctx, op.worktreeExtra ?? [], op.command);
  return { history, from, to, op, target, drift: currentHash !== expected.stateHash };
}

export function writeUndoSnapshot(
  ctx: SnapshotContext,
  eventId: string,
  label: "before" | "after" | "current",
  extraWorktreeRels: string[] = [],
  command?: string,
  options: SnapshotWriteOptions = {},
): UndoSnapshotRef {
  const journalRoot = journalDir(ctx.workspaceDir);
  const file = path.join(journalRoot, SNAPSHOT_PREFIX, `${eventId}-${label}`);
  fs.rmSync(file, { recursive: true, force: true });
  fs.mkdirSync(file, { recursive: true });
  const baseEntries = snapshotEntries(ctx, command, options);
  const entries = [
    ...baseEntries,
    ...extraWorktreeEntries(ctx, extraWorktreeRels, new Set(baseEntries.map((entry) => entry.name))),
  ];
  const head = readHeadDirect(ctx.repoRoot);
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = scopedSidequests(ctx.homeDir, mainRepoRoot);
  const captured: SnapshotEntry[] = [];
  for (const entry of entries) {
    const dest = path.join(file, ...entry.name.split("/"));
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    try {
      fs.copyFileSync(entry.sourcePath, dest, fs.constants.COPYFILE_FICLONE);
      if (/^workspace\/worktrees\/[^/]+\/pending\.json$/.test(entry.name)) {
        const pending: unknown = JSON.parse(fs.readFileSync(dest, "utf8"));
        if (isObjectOrNull(pending) && pending !== null && "version" in pending &&
          (pending.version === 1 || pending.version === 2)) {
          // Replay must restore the same default-owner projection that the command read.
          fs.writeFileSync(dest, JSON.stringify(resetPendingOwnershipToV3(pending, dest), null, 2) + "\n", "utf8");
        }
      }
    } catch (err) {
      // A transient present at enumeration can be renamed away by an atomic
      // write before this copy runs. That vanished sidecar is not undo
      // evidence, so skip it rather than aborting the whole snapshot.
      if ((/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code === "ENOENT") {
        continue;
      }
      throw err;
    }
    captured.push(entry);
  }
  const stateInfo = snapshotStateInfo(ctx);
  const stateHash = hashEntries(
    captured.filter((entry) => !entry.restoreOnly).map((entry) => ({
      name: entry.name,
      sourcePath: path.join(file, ...entry.name.split("/")),
    })),
    stateInfo,
  );
  const manifest: SnapshotManifest = {
    kind: "soda-undo-snapshot",
    version: SNAPSHOT_VERSION,
    createdAt: new Date().toISOString(),
    repoRoot: mainRepoRoot,
    worktree: ctx.wtName,
    head: head.sha,
    ref: head.ref,
    stateHash,
    workspaceFiles: captured.filter((entry) => entry.name.startsWith(WORKSPACE_PREFIX)).length,
    worktreeFiles: captured.filter((entry) => entry.name.startsWith(WORKTREE_PREFIX)).length,
    sidequests: Object.keys(sidequests.sidequests).length,
  };
  fs.writeFileSync(path.join(file, MANIFEST), JSON.stringify(manifest, null, 2) + "\n", "utf8");
  fs.writeFileSync(path.join(file, SIDEQUESTS), JSON.stringify(sidequests, null, 2) + "\n", "utf8");
  return {
    file,
    rel: path.relative(journalRoot, file).split(path.sep).join("/"),
    stateHash,
  };
}

function computeCurrentStateHash(
  ctx: SnapshotContext,
  extraWorktreeRels: string[] = [],
  command?: string,
): string {
  const base = snapshotEntries(ctx, command);
  const extra = extraWorktreeEntries(ctx, extraWorktreeRels, new Set(base.map((entry) => entry.name)));
  return hashEntries([...base, ...extra], snapshotStateInfo(ctx), true);
}

/**
 * Resolve rewind-style extra worktree paths to snapshot entries backed by their
 * current on-disk bytes. A path already present as a pending worktree entry is
 * skipped so the set stays identical to the one writeUndoSnapshot hashed. A path
 * with no file on disk is skipped so a snapshot never references absent bytes.
 * The passed set is mutated so repeated names never double count.
 */
function extraWorktreeEntries(ctx: SnapshotContext, extraRels: string[], existingNames: Set<string>): SnapshotEntry[] {
  const out: SnapshotEntry[] = [];
  for (const rel of extraRels) {
    const name = `${WORKTREE_PREFIX}${rel}`;
    if (existingNames.has(name)) {
      continue;
    }
    const sourcePath = path.join(path.dirname(ctx.workspaceDir), ...rel.split("/"));
    if (!fs.existsSync(sourcePath)) {
      continue;
    }
    existingNames.add(name);
    out.push({ name, sourcePath });
  }
  return out;
}

/**
 * Build the recorder rewind uses to hand the undo engine the tracked paths it
 * overwrites outside any changelist. Each path is copied, at its pre-command
 * bytes, into the already-written before snapshot so the later re-hash still
 * sees the original content after rewind has replaced it on disk. Paths are
 * deduped and resolved with the same formula pending worktree files use so the
 * before, after, and guard hashes cover an identical set.
 */
export function createUndoWorktreeRecorder(ctx: SnapshotContext, eventId: string, command?: string): UndoWorktreeRecorder {
  const seen = new Set<string>();
  const beforeWorktreeRoot = path.join(
    journalDir(ctx.workspaceDir),
    SNAPSHOT_PREFIX,
    `${eventId}-before`,
    WORKTREE_PREFIX.slice(0, -1),
  );
  let beforeSettled = false;
  let beforeRewritten = false;
  let settleFailure: string | undefined;
  // The before snapshot is written at begin, before buildContext runs
  // autoDiscoverPending. A file edited or deleted raw outside any changelist
  // only becomes pending during that context build, so at begin neither its
  // pending entry nor its worktree bytes are captured, while the settled steady
  // state a later undo/redo reconstructs holds both. That asymmetry made redo's
  // current-vs-before guard see phantom drift, made undo's git reset --hard
  // overlay drop the raw bytes of any file rewind does not itself overwrite, and
  // hid raw worktree changes from the state hash entirely, so a command that
  // only restored them looked like it changed nothing. Rebuilding the whole
  // before snapshot from the settled state captures every settled workspace file
  // and every pending worktree file, so before equals the settled pre-command
  // state. Settling is idempotent and must run before any command mutation, so
  // both the context build hook and rewind's per-path stash below drive it. The
  // per-path stash still covers files rewind overwrites that are not pending,
  // such as a rewind whose pre-command bytes already match HEAD.
  const settleBefore = (): void => {
    if (beforeSettled) {
      return;
    }
    beforeSettled = true;
    try {
      // Rewriting a snapshot copies every captured file, so skip it when the
      // context build moved nothing. The begin snapshot already describes the
      // settled state in that case, and its recorded hash proves it.
      if (snapshotStateHashOnDisk(ctx, eventId) === computeCurrentStateHash(ctx, [], command)) {
        return;
      }
      beforeRewritten = true;
      writeUndoSnapshot(ctx, eventId, "before", [], command);
    } catch (err) {
      // Undo capture is forensic. It must never fail the user's command, so
      // swallow the failure and report it instead. A rewrite that threw partway
      // leaves a snapshot that may not describe any real state, so the caller
      // must refuse to record an undo entry rather than record one backed by
      // bytes it cannot trust.
      settleFailure = err instanceof Error ? err.message : String(err);
    }
  };
  return {
    record(repoRel: string): void {
      settleBefore();
      const abs = path.resolve(ctx.repoRoot, repoRel);
      const rel = path.relative(path.dirname(ctx.workspaceDir), abs).split(path.sep).join("/");
      if (rel === "" || rel.startsWith("..") || path.isAbsolute(rel) || seen.has(rel)) {
        return;
      }
      seen.add(rel);
      if (!fs.existsSync(abs)) {
        return;
      }
      const dest = path.join(beforeWorktreeRoot, ...rel.split("/"));
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.copyFileSync(abs, dest);
    },
    entries(): string[] {
      return [...seen];
    },
    settle(): void {
      settleBefore();
    },
    settled(): boolean {
      return beforeRewritten;
    },
    failure(): string | undefined {
      return settleFailure;
    },
  };
}

/**
 * Read the hash a snapshot directory recorded for itself. Returns undefined when
 * the manifest is absent or unreadable so callers fall back to rebuilding rather
 * than trusting a hash they cannot verify.
 */
function snapshotStateHashOnDisk(ctx: SnapshotContext, eventId: string): string | undefined {
  const manifestPath = path.join(journalDir(ctx.workspaceDir), SNAPSHOT_PREFIX, `${eventId}-before`, MANIFEST);
  try {
    return (/* SAFETY: asserted as SnapshotManifest. */ JSON.parse(fs.readFileSync(manifestPath, "utf8")) as SnapshotManifest).stateHash;
  } catch {
    return undefined;
  }
}

/**
 * Re-hash a before snapshot after rewind stashed the pre-command bytes of the
 * paths it overwrote. The begin-time state descriptor is reused so only the
 * added worktree bytes move the hash, and the manifest is rewritten so its
 * recorded hash keeps matching the directory it describes.
 */
function rehashBeforeSnapshot(ctx: SnapshotContext, eventId: string, stateInfo: string | undefined): UndoSnapshotRef {
  const journalRoot = journalDir(ctx.workspaceDir);
  const file = path.join(journalRoot, SNAPSHOT_PREFIX, `${eventId}-before`);
  const entries: SnapshotEntry[] = [];
  for (const prefix of [WORKSPACE_PREFIX, WORKTREE_PREFIX]) {
    const root = path.join(file, prefix.slice(0, -1));
    for (const rel of listSnapshotFiles(root)) {
      entries.push({ name: `${prefix}${rel}`, sourcePath: path.join(root, ...rel.split("/")) });
    }
  }
  const stateHash = hashEntries(entries, stateInfo);
  const manifestPath = path.join(file, MANIFEST);
  if (fs.existsSync(manifestPath)) {
    const manifest = /* SAFETY: asserted as SnapshotManifest. */ JSON.parse(fs.readFileSync(manifestPath, "utf8")) as SnapshotManifest;
    manifest.stateHash = stateHash;
    manifest.worktreeFiles = entries.filter((entry) => entry.name.startsWith(WORKTREE_PREFIX)).length;
    fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", "utf8");
  }
  return {
    file,
    rel: path.relative(journalRoot, file).split(path.sep).join("/"),
    stateHash,
  };
}

function snapshotEntries(ctx: SnapshotContext, command?: string, options: SnapshotWriteOptions = {}): SnapshotEntry[] {
  // Capture and restore use the same protected roots so omitted operational
  // children are neither hashed nor removed by replay.
  const workspaceEntries = workspaceFiles(ctx.workspaceDir, protectedWorkspaceRoots(ctx)).flatMap((rel): SnapshotEntry[] => {
    const sourcePath = path.join(ctx.workspaceDir, rel);
    if (isExcludedRegisteredTempResidue(sourcePath, ctx)) {
      return [];
    }
    return [{
      name: `${WORKSPACE_PREFIX}${rel}`,
      sourcePath,
    }];
  });
  if (capturesDurableWorkspaceOnly(command)) {
    if (!options.restoreOnlyWorktreePayload) {
      return workspaceEntries;
    }
    const pendingEntries = pendingWorktreeFiles(ctx.workspaceDir, ctx.wtName);
    const pendingNames = new Set(pendingEntries.map((entry) => entry.name));
    for (const rel of options.restoreOnlyWorktreeRels ?? []) {
      const name = `${WORKTREE_PREFIX}${rel}`;
      if (pendingNames.has(name)) {
        continue;
      }
      const sourcePath = path.join(path.dirname(ctx.workspaceDir), ...rel.split("/"));
      if (fs.existsSync(sourcePath)) {
        pendingEntries.push({ name, sourcePath });
        pendingNames.add(name);
      }
    }
    return [
      ...workspaceEntries,
      ...pendingEntries.map((entry) => ({ ...entry, restoreOnly: true })),
    ];
  }
  return [...workspaceEntries, ...pendingWorktreeFiles(ctx.workspaceDir, ctx.wtName)];
}

function isExcludedRegisteredTempResidue(sourcePath: string, ctx: SnapshotContext): boolean {
  const descriptor = findPersistentStoreDescriptorForPath(sourcePath, {
    repoRoot: ctx.repoRoot,
    workspaceDir: ctx.workspaceDir,
    wtName: ctx.wtName,
    homeDir: ctx.homeDir,
  });
  if (!descriptor) {
    return false;
  }
  return descriptor.classification === "ephemeral" && descriptor.doctorAction !== "none" && descriptor.matchMode === "custom";
}

/**
 * Reduce one snapshot entry to the bytes the state hash covers.
 *
 * Workspace JSON stores carry bookkeeping timestamps that move whenever a
 * command rewrites the file, even when it rewrites identical content. Hashing
 * those raw bytes makes a command that changed nothing look like a state
 * change, which puts a spurious entry on the strict-LIFO undo stack and buries
 * the operation the user actually wants to undo. Canonicalize such a store the
 * same way semanticFingerprint canonicalizes streams.json so only semantic
 * content reaches the hash. Worktree bytes are user content and are never
 * canonicalized. A store that does not parse is hashed raw, because its bytes
 * are then the only meaning available.
 */
function entryHashBytes(entry: SnapshotEntry, data: Buffer): Buffer {
  if (!entry.name.startsWith(WORKSPACE_PREFIX) || !entry.name.endsWith(".json")) {
    return data;
  }
  try {
    return Buffer.from(stableStringify(normalizeStateValue(JSON.parse(data.toString("utf8")))), "utf8");
  } catch {
    return data;
  }
}

function hashEntries(entries: SnapshotEntry[], stateInfo?: string, skipMissing = false): string {
  const hash = crypto.createHash("sha256");
  for (const entry of [...entries].sort((a, b) => a.name.localeCompare(b.name))) {
    let data: Buffer;
    try {
      data = fs.readFileSync(entry.sourcePath);
    } catch (err) {
      // A transient present at enumeration can be renamed away by an atomic
      // write before this read runs. writeUndoSnapshot skips such an entry, so
      // a hash of live sources must skip it too or the two disagree.
      if (skipMissing && (/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code === "ENOENT") {
        continue;
      }
      throw err;
    }
    hash.update(entry.name, "utf8");
    hash.update("\0");
    hash.update(entryHashBytes(entry, data));
    hash.update("\0");
  }
  if (stateInfo !== undefined) {
    hash.update("state", "utf8");
    hash.update("\0");
    hash.update(stateInfo, "utf8");
    hash.update("\0");
  }
  return hash.digest("hex");
}

function semanticFingerprint(ctx: SnapshotContext, command?: string): string {
  const hash = crypto.createHash("sha256");
  for (const entry of snapshotEntries(ctx, command).sort((a, b) => a.name.localeCompare(b.name))) {
    hash.update(entry.name, "utf8");
    hash.update("\0");
    if (entry.name === `${WORKSPACE_PREFIX}streams.json`) {
      const streams = /* SAFETY: asserted as unknown. */ JSON.parse(fs.readFileSync(entry.sourcePath, "utf8")) as unknown;
      hash.update(stableStringify(normalizeStateValue(streams)), "utf8");
    } else {
      hash.update(fs.readFileSync(entry.sourcePath));
    }
    hash.update("\0");
  }
  hash.update("state", "utf8");
  hash.update("\0");
  hash.update(snapshotStateInfo(ctx), "utf8");
  hash.update("\0");
  return hash.digest("hex");
}

function snapshotStateInfo(ctx: SnapshotContext): string {
  const head = readHeadDirect(ctx.repoRoot);
  const streams = normalizeStateValue(safeReadStreams(ctx.workspaceDir));
  return stableStringify({
    worktree: ctx.wtName,
    head: head.sha ?? null,
    ref: head.ref ?? null,
    streams,
  });
}

function normalizeStateValue<TUnparsed>(value: TUnparsed): JsonValue {
  if (Array.isArray(value)) {
    return value.map((entry) => normalizeStateValue(entry));
  }
  if (!value || !isObjectOrNull(value)) {
    return /* SAFETY: asserted as JsonValue. */ value as JsonValue;
  }
  const out: JsonObject = {};
  for (const [key, entry] of Object.entries(/* SAFETY: asserted as JsonObject. */ value as JsonObject)) {
    if (key === "createdAt" || key === "updatedAt") {
      continue;
    }
    out[key] = normalizeStateValue(entry);
  }
  return out;
}

function stableStringify<TUnparsed>(value: TUnparsed): string {
  if (Array.isArray(value)) {
    return `[${value.map((entry) => stableStringify(entry)).join(",")}]`;
  }
  if (value && isObjectOrNull(value)) {
    const entries = Object.entries(/* SAFETY: asserted as JsonObject. */ value as JsonObject).sort(([a], [b]) => a.localeCompare(b));
    return `{${entries.map(([key, entry]) => `${JSON.stringify(key)}:${stableStringify(entry)}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

function snapshotCreatedAtMs(snapshotPath: string): number {
  const manifestPath = path.join(snapshotPath, MANIFEST);
  if (fs.existsSync(manifestPath)) {
    try {
      type AssertionContract = { createdAt?: unknown };
const manifest = /* SAFETY: asserted as AssertionContract. */ JSON.parse(fs.readFileSync(manifestPath, "utf8")) as AssertionContract;
      const createdAtMs = isRuntimeString(manifest.createdAt) ? Date.parse(manifest.createdAt) : Number.NaN;
      if (Number.isFinite(createdAtMs)) {
        return createdAtMs;
      }
    } catch {
      // A malformed orphan is still measurable and reportable using filesystem time.
    }
  }
  return fs.statSync(snapshotPath).mtimeMs;
}

function removeTreeAndCount(root: string): number {
  let bytes = 0;
  const stack: Array<{ path: string; phase: "walk" | "rmdir" }> = [{ path: root, phase: "walk" }];
  while (stack.length > 0) {
    const item = stack.pop()!;
    if (item.phase === "rmdir") {
      try {
        fs.rmdirSync(item.path);
      } catch {
        // A dir that vanished or is not empty after a partial walk is reported
        // by the reclaim caller if the root remains.
      }
      continue;
    }
    let names: string[];
    try {
      names = fs.readdirSync(item.path);
    } catch {
      continue;
    }
    stack.push({ path: item.path, phase: "rmdir" });
    for (const name of names) {
      const absolute = path.join(item.path, name);
      try {
        const stat = fs.lstatSync(absolute);
        // lstat keeps the walk on the link itself. Unlink the link and never
        // descend, or a junction back into the tree could loop forever.
        if (stat.isSymbolicLink()) {
          fs.unlinkSync(absolute);
          continue;
        }
        if (stat.isDirectory()) {
          stack.push({ path: absolute, phase: "walk" });
        } else {
          if (stat.isFile()) {
            bytes += stat.size;
          }
          fs.unlinkSync(absolute);
        }
      } catch {
        // An entry that vanished mid-walk frees nothing measurable.
      }
    }
  }
  return bytes;
}

function fileByteSize(target: string): number {
  try {
    return fs.lstatSync(target).size;
  } catch {
    return 0;
  }
}

const UNDO_PROGRESS_INTERVAL_MS = 80;

function makeUndoProgress(
  onProgress: ((update: UndoHygieneProgress) => void) | undefined,
  phase: "scan" | "cleanup",
  total: number,
): (current: number, final?: boolean) => void {
  if (!onProgress) {
    return () => {};
  }
  let lastEmitMs = 0;
  return (current, final = false) => {
    const nowMs = Date.now();
    // Throttle to a fixed cadence so the stderr spinner advances smoothly under
    // a synchronous scan that blocks the event loop, without flooding the
    // stream. The final tick always emits so the last frame shows the total.
    if (!final && nowMs - lastEmitMs < UNDO_PROGRESS_INTERVAL_MS) {
      return;
    }
    lastEmitMs = nowMs;
    onProgress({ phase, current, total });
  };
}

async function restoreUndoSnapshot(
  ctx: SnapshotContext,
  file: string,
  worktreeOverlay?: string,
  worktreeScope?: string[],
): Promise<void> {
  const manifestPath = path.join(file, MANIFEST);
  if (!fs.existsSync(manifestPath)) {
    throw new SodaError({ sdMessage: "soda: undo snapshot is missing manifest.json." });
  }
  const manifest = /* SAFETY: asserted as SnapshotManifest. */ JSON.parse(fs.readFileSync(manifestPath, "utf8")) as SnapshotManifest;
  if (manifest.kind !== "soda-undo-snapshot" || manifest.version !== SNAPSHOT_VERSION) {
    throw new SodaError({ sdMessage: "soda: undo snapshot format is not supported." });
  }

  const workspace = prepareSnapshotWorkspace(ctx, file);
  if (worktreeOverlay !== undefined) {
    prepareSnapshotWorkspace(ctx, worktreeOverlay);
  }
  const currentStreams = safeReadStreams(ctx.workspaceDir);
  const currentHead = readHeadDirect(ctx.repoRoot).sha;
  replaceWorkspaceFiles(ctx, workspace);
  const restoredStreams = safeReadStreams(ctx.workspaceDir);
  restoreStreamRefs(ctx.repoRoot, currentStreams, restoredStreams);
  if (worktreeScope && worktreeScope.length > 0 && currentHead === manifest.head) {
    restoreScopedWorktreeFiles(ctx, file, worktreeScope, worktreeOverlay);
  } else {
    restoreHead(ctx.repoRoot, manifest);
    restoreWorktreeFiles(ctx, file, worktreeOverlay);
  }
  restoreDeletedPendingFiles(ctx);
  await restoreSidequests(ctx, file);
}

interface PreparedSnapshotWorkspace {
  sourceRoot: string;
  sourceFiles: string[];
  currentFiles: string[];
  directories: string[];
  ownershipFiles: ReadonlyMap<string, Buffer>;
}

function prepareSnapshotWorkspace(ctx: SnapshotContext, snapshotDir: string): PreparedSnapshotWorkspace {
  const protectedRoots = protectedWorkspaceRoots(ctx);
  // SAFETY: workspaceFiles records only absolute directory paths in this empty array.
  const observed = { worktrees: new Set<string>(), directories: [] as string[] };
  const currentFiles = workspaceFiles(ctx.workspaceDir, protectedRoots, observed);
  const completeProtectedRoots = [...protectedRoots, ...observed.worktrees];
  const sourceRoot = path.join(snapshotDir, "workspace");
  const snapshotProtectedRoots = completeProtectedRoots.map((root) => {
    const rel = path.relative(path.resolve(ctx.workspaceDir), path.resolve(root));
    return path.join(sourceRoot, rel);
  });
  const sourceFiles = workspaceFiles(sourceRoot, snapshotProtectedRoots);
  const ownershipFiles = new Map<string, Buffer>();
  for (const rel of sourceFiles) {
    assertSafeArchivePath(rel);
    if (!/^worktrees\/[^/]+\/(?:pending|carry-journal)\.json$/.test(rel)) {
      continue;
    }
    const sourcePath = path.join(sourceRoot, ...rel.split("/"));
    const bytes = fs.readFileSync(sourcePath);
    const isPending = path.basename(rel) === "pending.json";
    const hint = "Keep this snapshot unchanged. Restore only current-schema ownership data. Do not run an older Soda writer in this workspace.";
    let value: unknown;
    try {
      value = JSON.parse(bytes.toString("utf8"));
    } catch (cause) {
      const code = isPending ? "PENDING_STATE_INVALID" : "CARRY_STATE_INVALID";
      throw new SodaError({
        code,
        detail: { code, store: sourcePath },
        sdMessage: `soda: undo snapshot ownership data is not valid JSON at ${sourcePath}.`,
        hint,
        cause,
      });
    }
    try {
      if (isPending) {
        parsePendingV3(value, sourcePath);
      } else {
        parseCarryJournalV2(value, sourcePath);
      }
    } catch (cause) {
      if (!(cause instanceof SodaError)) {
        throw cause;
      }
      throw new SodaError({
        code: cause.code,
        sdMessage: cause.sdMessage,
        detail: cause.detail,
        hint,
        cause,
      });
    }
    ownershipFiles.set(rel, bytes);
  }
  return { sourceRoot, sourceFiles, currentFiles, directories: observed.directories, ownershipFiles };
}

function replaceWorkspaceFiles(ctx: SnapshotContext, workspace: PreparedSnapshotWorkspace): void {
  // Remove only ordinary files the capture traversal could have recorded.
  for (const rel of workspace.currentFiles) {
    fs.rmSync(path.join(ctx.workspaceDir, ...rel.split("/")), { force: true });
  }
  // Files can leave a directory empty when the saved image replaces it with a
  // file. Prune only directories this traversal observed, deepest first, and
  // never recurse through or remove an operational/worktree container.
  for (const directory of workspace.directories) {
    try {
      const stat = fs.lstatSync(directory);
      if (!stat.isDirectory() || stat.isSymbolicLink()) {
        continue;
      }
      if (fs.readdirSync(directory).length === 0) {
        fs.rmdirSync(directory);
      }
    } catch (err) {
      // SAFETY: the try block contains only filesystem calls that expose Node errno codes.
      const code = (err as NodeJS.ErrnoException).code;
      if (code !== "ENOENT" && code !== "ENOTEMPTY" && code !== "ENOTDIR") {
        throw err;
      }
    }
  }
  // Legacy images can contain operational children that capture now omits;
  // apply the same protected-root and nested-worktree rules before copying.
  for (const rel of workspace.sourceFiles) {
    const dest = path.join(ctx.workspaceDir, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    const ownership = workspace.ownershipFiles.get(rel);
    if (ownership !== undefined) {
      atomicWriteFileSync(dest, ownership);
    } else {
      fs.copyFileSync(path.join(workspace.sourceRoot, ...rel.split("/")), dest);
    }
  }
}

function restoreWorktreeFiles(ctx: SnapshotContext, snapshotDir: string, worktreeOverlay?: string): void {
  if (ctx.repoRoot && fs.existsSync(path.join(ctx.repoRoot, ".git"))) {
    const head = readHeadDirect(ctx.repoRoot).sha;
    if (head) {
      const reset = pal.worktree.resetHard(head, ctx.repoRoot);
      if (reset.status !== 0) {
        throw new SodaError({ sdMessage: `soda: failed to reset worktree during undo: ${reset.stderr.trim()}` });
      }
    }
  }
  for (const sourceRoot of [
    path.join(snapshotDir, "worktree"),
    ...(worktreeOverlay ? [path.join(worktreeOverlay, "worktree")] : []),
  ]) {
    for (const rel of listSnapshotFiles(sourceRoot)) {
      assertSafeArchivePath(rel);
      const dest = path.join(ctx.repoRoot, rel);
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.copyFileSync(path.join(sourceRoot, ...rel.split("/")), dest);
    }
  }
}

function restoreScopedWorktreeFiles(
  ctx: SnapshotContext,
  snapshotDir: string,
  worktreeScope: string[],
  worktreeOverlay?: string,
): void {
  const sourceRoots = [
    path.join(snapshotDir, "worktree"),
    ...(worktreeOverlay ? [path.join(worktreeOverlay, "worktree")] : []),
  ];
  for (const rel of worktreeScope) {
    assertSafeArchivePath(rel);
    const dest = path.join(ctx.repoRoot, ...rel.split("/"));
    let restored = false;
    for (const sourceRoot of sourceRoots) {
      const source = path.join(sourceRoot, ...rel.split("/"));
      if (!fs.existsSync(source)) {
        continue;
      }
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.copyFileSync(source, dest);
      restored = true;
    }
    if (!restored) {
      fs.rmSync(dest, { force: true });
    }
  }
}

function restoreDeletedPendingFiles(ctx: SnapshotContext): void {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      if (file.action === "delete") {
        fs.rmSync(file.workspacePath, { force: true });
      }
    }
  }
}

function restoreHead(repoRoot: string, manifest: SnapshotManifest): void {
  if (!manifest.head) {
    return;
  }
  if (manifest.ref?.startsWith("refs/heads/")) {
    const update = pal.refs.updateRef(manifest.ref, manifest.head, repoRoot);
    if (update.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to restore ${manifest.ref}: ${update.stderr.trim()}` });
    }
    const branch = manifest.ref.replace(/^refs\/heads\//, "");
    const checkout = pal.worktree.checkout(branch, repoRoot);
    if (checkout.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to checkout ${branch}: ${checkout.stderr.trim()}` });
    }
    return;
  }
  const checkout = pal.worktree.checkoutDetach(manifest.head, repoRoot);
  if (checkout.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to checkout ${manifest.head}: ${checkout.stderr.trim()}` });
  }
}

function restoreStreamRefs(
  repoRoot: string,
  before: ReturnType<typeof safeReadStreams>,
  after: ReturnType<typeof safeReadStreams>,
): void {
  for (const name of Object.keys(before.streams)) {
    if (name !== "default" && !after.streams[name]) {
      pal.refs.deleteRef(`refs/sd/streams/${name}`, repoRoot);
    }
  }
  for (const [name, stream] of Object.entries(after.streams)) {
    if (name === "default" || !stream.tip) {
      continue;
    }
    const update = pal.refs.updateRef(`refs/sd/streams/${name}`, stream.tip, repoRoot);
    if (update.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to restore stream ${name}: ${update.stderr.trim()}` });
    }
  }
}

async function restoreSidequests(ctx: SnapshotContext, snapshotDir: string): Promise<void> {
  const sidequests = path.join(snapshotDir, SIDEQUESTS);
  if (!fs.existsSync(sidequests)) {
    return;
  }
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const parsed = /* SAFETY: asserted as ReturnType<typeof readGlobalSidequests>. */ JSON.parse(fs.readFileSync(sidequests, "utf8")) as ReturnType<typeof readGlobalSidequests>;
  await mutateGlobalSidequests(ctx.homeDir, (registry) => {
    for (const [name, entry] of Object.entries(registry.sidequests)) {
      if (path.resolve(entry.repoRoot) === path.resolve(mainRepoRoot)) {
        delete registry.sidequests[name];
      }
    }
    for (const [name, entry] of Object.entries(parsed.sidequests ?? {})) {
      registry.sidequests[name] = { ...entry, repoRoot: mainRepoRoot };
    }
  });
}

function safeReadStreams(workspaceDir: string): ReturnType<typeof readStreams> {
  try {
    return readStreams(workspaceDir);
  } catch {
    return { schemaVersion: 4, streams: { default: { name: "default", createdAt: new Date(0).toISOString() } }, current: {} };
  }
}

function pendingWorktreeFiles(workspaceDir: string, wtName: string): SnapshotEntry[] {
  const pending = readPending(workspaceDir, wtName);
  const workspaceRoot = path.dirname(workspaceDir);
  return pendingWorktreeRels(pending, workspaceRoot, workspaceDir).map((rel) => ({
    name: `${WORKTREE_PREFIX}${rel}`,
    sourcePath: path.join(workspaceRoot, ...rel.split("/")),
  }));
}

function pendingWorktreeRelsFromSnapshot(ctx: SnapshotContext, snapshotFile: string): string[] {
  const snapshotWorkspaceDir = path.join(snapshotFile, WORKSPACE_PREFIX.slice(0, -1));
  const pending = readPending(snapshotWorkspaceDir, ctx.wtName);
  return pendingWorktreeRels(pending, path.dirname(ctx.workspaceDir), repoWorkspaceDir(ctx.repoRoot));
}

function pendingWorktreeRels(
  pending: ReturnType<typeof readPending>,
  workspaceRoot: string,
  excludedRoot?: string,
): string[] {
  const rels: string[] = [];
  const resolvedExcludedRoot = excludedRoot ? path.resolve(excludedRoot) : undefined;
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      const resolvedWorkspacePath = path.resolve(file.workspacePath);
      if (file.action === "delete" || !fs.existsSync(resolvedWorkspacePath)) {
        continue;
      }
      if (resolvedExcludedRoot) {
        const excludedRel = path.relative(resolvedExcludedRoot, resolvedWorkspacePath);
        if (excludedRel === "" || (!excludedRel.startsWith("..") && !path.isAbsolute(excludedRel))) {
          continue;
        }
      }
      const rel = path.relative(workspaceRoot, resolvedWorkspacePath).split(path.sep).join("/");
      if (rel.startsWith("..") || path.isAbsolute(rel)) {
        continue;
      }
      rels.push(rel);
    }
  }
  return rels;
}

function workspaceFiles(
  workspaceDir: string,
  protectedRoots: string[] = [],
  observation?: { worktrees: Set<string>; directories: string[] },
): string[] {
  const out: string[] = [];
  const resolvedProtectedRoots = protectedRoots.map((root) => path.resolve(root));
  const walk = (dir: string, prefix: string): void => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      // `journal`/`carry-guard` are undo bookkeeping. `git-hooks` is the git
      // interlock install: tooling state managed by bootstrap and `sd doctor`,
      // not undoable changelist state, so its presence must not perturb the
      // snapshot hash or a redo will falsely see "workspace changed". `vdiff`
      // is soda's own transient runtime scratch. Its atomic-write temp sidecars
      // are renamed between enumeration and copy, so capturing them races the
      // worker and is never undoable state.
      if (
        entry.name === "journal"
        || entry.name === "carry-guard"
        || entry.name === "git-hooks"
        || entry.name === "vdiff"
      ) {
        continue;
      }
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const abs = path.join(dir, entry.name);
      if (resolvedProtectedRoots.some((root) => isPathWithinRoot(root, abs))) {
        continue;
      }
      if (entry.isDirectory()) {
        if (containsGitMarker(abs)) {
          observation?.worktrees.add(path.resolve(abs));
          continue;
        }
        walk(abs, rel);
        observation?.directories.push(path.resolve(abs));
      } else if (entry.isFile()) {
        if (
          NON_UNDOABLE_WORKSPACE_ENTRIES.has(entry.name)
          || rel.split("/").includes("carry-guard")
        ) {
          continue;
        }
        out.push(rel);
      }
    }
  };
  if (fs.existsSync(workspaceDir)) {
    walk(workspaceDir, "");
  }
  return out.sort();
}

function protectedWorkspaceRoots(ctx: SnapshotContext): string[] {
  const workspaceRoot = path.resolve(ctx.workspaceDir);
  const roots = new Set<string>([path.resolve(workspaceRoot, "sidequests")]);
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = scopedSidequests(ctx.homeDir, mainRepoRoot);
  for (const entry of Object.values(sidequests.sidequests)) {
    const root = path.resolve(entry.path);
    if (isStrictlyWithinPath(workspaceRoot, root)) {
      roots.add(root);
    }
  }
  return [...roots];
}

function isPathWithinRoot(root: string, candidate: string): boolean {
  const relative = path.relative(path.resolve(root), path.resolve(candidate));
  return relative === ""
    || (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative));
}

function isStrictlyWithinPath(root: string, candidate: string): boolean {
  const relative = path.relative(path.resolve(root), path.resolve(candidate));
  return relative !== ""
    && relative !== ".."
    && !relative.startsWith(`..${path.sep}`)
    && !path.isAbsolute(relative);
}

function containsGitMarker(dir: string): boolean {
  return fs.existsSync(path.join(dir, ".git"));
}

function scopedSidequests(homeDir: string, repoRoot: string): ReturnType<typeof readGlobalSidequests> {
  const registry = readGlobalSidequests(homeDir);
  const sidequests = Object.fromEntries(
    Object.entries(registry.sidequests).filter(([, entry]) => path.resolve(entry.repoRoot) === path.resolve(repoRoot)),
  );
  return { version: registry.version, sidequests };
}

function evictUndoHistory(workspaceDir: string, history: UndoHistory, retention: UndoRetention): UndoOperation[] {
  const countKeepFrom = Math.max(0, history.undo.length - retention.maxEntries);
  const floorKeepFrom = Math.max(0, history.undo.length - retention.minEntries);
  let byteKeepFrom = 0;
  let bytes = 0;
  const budget = { files: 100_000 };

  for (let index = history.undo.length - 1; index >= 0; index -= 1) {
    const measured = measureOperationSnapshotBytes(workspaceDir, history.undo[index]!, retention.maxBytes - bytes, budget);
    if (measured.exceeded) {
      byteKeepFrom = Math.max(index + 1, floorKeepFrom);
      break;
    }
    bytes += measured.bytes;
  }

  const evictCount = Math.min(
    Math.max(countKeepFrom, byteKeepFrom),
    Math.max(0, history.undo.length - retention.minEntries),
  );
  return history.undo.splice(0, evictCount);
}

type MeasureOperationSnapshotBytesResultContract = { bytes: number; exceeded: boolean };
function measureOperationSnapshotBytes(
  workspaceDir: string,
  operation: UndoOperation,
  remainingBytes: number,
  budget: { files: number },
): MeasureOperationSnapshotBytesResultContract {
  if (remainingBytes < 0) {
    return { bytes: 0, exceeded: true };
  }
  let bytes = 0;
  const snapshotRoot = path.join(journalDir(workspaceDir), SNAPSHOT_PREFIX);
  const stack = [
    path.join(snapshotRoot, `${operation.eventId}-before`),
    path.join(snapshotRoot, `${operation.eventId}-after`),
    path.join(snapshotRoot, `${operation.eventId}-current`),
  ];
  while (stack.length > 0) {
    const current = stack.pop()!;
    if (!fs.existsSync(current)) {
      continue;
    }
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const entryPath = path.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(entryPath);
      } else if (entry.isFile()) {
        budget.files -= 1;
        if (budget.files < 0) {
          return { bytes, exceeded: true };
        }
        bytes += fs.statSync(entryPath).size;
        if (bytes > remainingBytes) {
          return { bytes, exceeded: true };
        }
      }
    }
  }
  return { bytes, exceeded: false };
}

/**
 * Clear the redo stack, keeping any drift those entries were holding.
 *
 * Recording a new operation invalidates every redo entry, but the drift an undo
 * set aside is the user's own uncommitted work and did not become invalid just
 * because history moved on. Move it to the retained stash list and drop only the
 * snapshots that no longer describe anything. The list is bounded by the same
 * entry count as the undo history so it cannot grow without limit, and evicting
 * a stash reclaims its snapshot directory.
 */
function discardRedoRetainingStashes(ctx: SnapshotContext, history: UndoHistory, retention: UndoRetention): void {
  const discardedAt = new Date().toISOString();
  const retained = history.stashes ?? [];
  for (const operation of history.redo) {
    if (operation.stash) {
      retained.push({
        eventId: operation.eventId,
        command: operation.command,
        recordedAt: operation.recordedAt,
        discardedAt,
        stash: operation.stash,
      });
      continue;
    }
    // No drift rode on this entry, so its before/after pair is now unreachable.
    cleanupEventSnapshots(ctx, operation.eventId);
  }
  history.redo = [];
  const evicted = retained.splice(0, Math.max(0, retained.length - retention.maxEntries));
  for (const entry of evicted) {
    try {
      fs.rmSync(path.join(journalDir(ctx.workspaceDir), entry.stash.rel), { recursive: true, force: true });
    } catch {
      // A stash that cannot be reclaimed is left for the hygiene sweep. Failing
      // the user's command over reclaimable disk would be the wrong trade.
    }
  }
  history.stashes = retained.length > 0 ? retained : undefined;
}

function enterUndoHistory(
  ctx: SnapshotContext,
  history: UndoHistory,
  operation: UndoOperation,
  retention = resolveUndoRetention(ctx),
): string | undefined {
  history.undo.push(operation);
  const evicted = evictUndoHistory(ctx.workspaceDir, history, retention);
  writeUndoHistory(ctx.workspaceDir, history);
  let cleanupReason: string | undefined;
  for (const removed of evicted) {
    try {
      cleanupEventSnapshots(ctx, removed.eventId);
    } catch (err) {
      cleanupReason ??= `undo retention left reclaimable snapshots: ${err instanceof Error ? err.message : String(err)}`;
    }
  }
  return cleanupReason;
}

function resolveUndoRetention(ctx: SnapshotContext): UndoRetention {
  const resolver = new ConfigResolver({
    repoRoot: ctx.repoRoot,
    workspaceDir: ctx.workspaceDir,
    homeDir: ctx.homeDir,
  });
  return undoRetentionFromConfig((key) => resolver.resolve(key)?.value);
}

function writeUndoHistory(workspaceDir: string, history: UndoHistory): void {
  const p = undoHistoryPath(workspaceDir);
  atomicWriteFileSync(p, JSON.stringify(history, null, 2) + "\n");
}

function emptyHistory(): UndoHistory {
  return { version: INDEX_VERSION, undo: [], redo: [] };
}

function assertSafeArchivePath(rel: string): void {
  if (rel === "" || rel.includes("\0") || path.isAbsolute(rel) || rel.split("/").includes("..")) {
    throw new SodaError({ sdMessage: `soda: unsafe undo archive path ${JSON.stringify(rel)}.` });
  }
}

function listSnapshotFiles(root: string): string[] {
  const out: string[] = [];
  const walk = (dir: string, prefix: string): void => {
    if (!fs.existsSync(dir)) {
      return;
    }
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const abs = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(abs, rel);
      } else if (entry.isFile()) {
        out.push(rel);
      }
    }
  };
  walk(root, "");
  return out.sort();
}
