import crypto from "node:crypto";
import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { readHeadDirect, mainGitDir } from "../git/head.js";
import { pal } from "../git/pal.js";
import { readGlobalSidequests, mutateGlobalSidequests } from "../workspace/globalSidequests.js";
import { readPending } from "../workspace/pending.js";
import { readStreams } from "../workspace/streams.js";
import { findPersistentStoreDescriptorForPath } from "../workspace/persistentStores.js";
import { SodaError } from "../errors.js";
import { journalDir } from "./paths.js";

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
  ["opened", "opened manages the undo stack directly"],
  ["vdiff", "vdiff is a non-undoable visual inspection surface"],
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
  "git-hooks",
  "vdiff",
  "meta.json",
  "repo-id",
  ".lock",
  "state.json",
]);

function isNonUndoableCommand(command: string): boolean {
  return NON_UNDOABLE_COMMANDS.has(command);
}

function nonUndoableCommandReason(command: string): string {
  return NON_UNDOABLE_COMMANDS.get(command) ?? `${command} is non-undoable`;
}

function isNoopStreamInspection(command: string, beforeStateInfo: string | undefined, ctx: SnapshotContext): boolean {
  return command === "stream" && beforeStateInfo !== undefined && beforeStateInfo === snapshotStateInfo(ctx);
}

export interface UndoCaptureHandle {
  eligible: boolean;
  reason?: string;
  before?: UndoSnapshotRef;
  stateInfo?: string;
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
}

export interface UndoHistory {
  version: typeof INDEX_VERSION;
  undo: UndoOperation[];
  redo: UndoOperation[];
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
}

export function beginUndoCapture(ctx: SnapshotContext, command: string, argv: string[], eventId: string): UndoCaptureHandle {
  void argv;
  if (isNonUndoableCommand(command)) {
    return { eligible: false, reason: nonUndoableCommandReason(command) };
  }
  try {
    const before = writeUndoSnapshot(ctx, eventId, "before");
    return { eligible: true, before, stateInfo: snapshotStateInfo(ctx) };
  } catch (err) {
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
): UndoCaptureOutcome {
  void argv;
  if (isNonUndoableCommand(command)) {
    return { eligible: false, reason: nonUndoableCommandReason(command) };
  }
  if (!handle?.eligible || !handle.before) {
    return { eligible: false, reason: handle?.reason ?? "undo capture was not started" };
  }
  try {
    const after = writeUndoSnapshot(ctx, eventId, "after");
    if (isNoopStreamInspection(command, handle.stateInfo, ctx)) {
      return { eligible: false, reason: "read-only no-op stream inspection" };
    }
    if (after.stateHash === handle.before?.stateHash) {
      return { eligible: false, reason: "no undo record because state did not change" };
    }
    mutateUndoHistory(ctx.workspaceDir, (history) => {
      history.undo.push({
        eventId,
        command,
        argv,
        worktree,
        status,
        recordedAt: new Date().toISOString(),
        before: handle.before!,
        after,
      });
      history.redo = [];
    });
    return { eligible: true, snapshot: after };
  } catch (err) {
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
  const parsed = JSON.parse(fs.readFileSync(p, "utf8")) as UndoHistory;
  if (parsed.version !== INDEX_VERSION) {
    throw new SodaError({ sdMessage: `soda: undo history version ${parsed.version} is not supported.` });
  }
  return parsed;
}

export async function undoLast(ctx: SnapshotContext, eventId: string, dryRun = false): Promise<UndoOperation> {
  return moveHistoryEntry(ctx, "undo", eventId, dryRun);
}

export async function redoLast(ctx: SnapshotContext, eventId: string, dryRun = false): Promise<UndoOperation> {
  return moveHistoryEntry(ctx, "redo", eventId, dryRun);
}

async function moveHistoryEntry(ctx: SnapshotContext, direction: "undo" | "redo", eventId: string, dryRun = false): Promise<UndoOperation> {
  if (!eventId) {
    throw new SodaError({ sdMessage: `soda: ${direction} requires an eventId positional argument.` });
  }

  const history = readUndoHistory(ctx.workspaceDir);
  const from = direction === "undo" ? history.undo : history.redo;
  const to = direction === "undo" ? history.redo : history.undo;
  const op = from.at(-1);
  if (!op) {
    throw new SodaError({ sdMessage: `soda: nothing to ${direction}.` });
  }
  if (op.eventId !== eventId) {
    throw new SodaError({
      sdMessage: `soda: event id ${JSON.stringify(eventId)} does not match the next ${direction}able event ${JSON.stringify(op.eventId)}.`,
    });
  }
  const expected = direction === "undo" ? op.after : op.before;
  const target = direction === "undo" ? op.before : op.after;
  const currentHash = computeCurrentStateHash(ctx);
  if (currentHash !== expected.stateHash) {
    throw new SodaError({
      sdMessage: `soda: cannot ${direction}; workspace changed after ${op.command}.`,
      hint: "Run sd status, then submit, revert, or finish newer work before retrying.",
    });
  }
  if (dryRun) {
    return op;
  }
  await restoreUndoSnapshot(ctx, target.file);
  from.pop();
  to.push(op);
  writeUndoHistory(ctx.workspaceDir, history);
  return op;
}

export function writeUndoSnapshot(ctx: SnapshotContext, eventId: string, label: "before" | "after" | "current"): UndoSnapshotRef {
  const journalRoot = journalDir(ctx.workspaceDir);
  const file = path.join(journalRoot, SNAPSHOT_PREFIX, `${eventId}-${label}`);
  fs.rmSync(file, { recursive: true, force: true });
  fs.mkdirSync(file, { recursive: true });
  const entries = snapshotEntries(ctx);
  const head = readHeadDirect(ctx.repoRoot);
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = scopedSidequests(ctx.homeDir, mainRepoRoot);
  const captured: SnapshotEntry[] = [];
  for (const entry of entries) {
    const dest = path.join(file, ...entry.name.split("/"));
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    try {
      fs.copyFileSync(entry.sourcePath, dest);
    } catch (err) {
      // A transient present at enumeration can be renamed away by an atomic
      // write before this copy runs. That vanished sidecar is not undo
      // evidence, so skip it rather than aborting the whole snapshot.
      if ((err as NodeJS.ErrnoException).code === "ENOENT") {
        continue;
      }
      throw err;
    }
    captured.push(entry);
  }
  const stateInfo = snapshotStateInfo(ctx);
  const stateHash = hashEntries(
    captured.map((entry) => ({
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

function computeCurrentStateHash(ctx: SnapshotContext): string {
  return hashEntries(snapshotEntries(ctx), snapshotStateInfo(ctx));
}

function snapshotEntries(ctx: SnapshotContext): SnapshotEntry[] {
  const workspaceEntries = workspaceFiles(ctx.workspaceDir).flatMap((rel): SnapshotEntry[] => {
    const sourcePath = path.join(ctx.workspaceDir, rel);
    if (isExcludedRegisteredTempResidue(sourcePath, ctx)) {
      return [];
    }
    return [{
      name: `${WORKSPACE_PREFIX}${rel}`,
      sourcePath,
    }];
  });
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

function hashEntries(entries: SnapshotEntry[], stateInfo?: string): string {
  const hash = crypto.createHash("sha256");
  for (const entry of [...entries].sort((a, b) => a.name.localeCompare(b.name))) {
    const data = fs.readFileSync(entry.sourcePath);
    hash.update(entry.name, "utf8");
    hash.update("\0");
    hash.update(data);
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

function normalizeStateValue(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map((entry) => normalizeStateValue(entry));
  }
  if (!value || typeof value !== "object") {
    return value;
  }
  const out: Record<string, unknown> = {};
  for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
    if (key === "createdAt" || key === "updatedAt") {
      continue;
    }
    out[key] = normalizeStateValue(entry);
  }
  return out;
}

function stableStringify(value: unknown): string {
  if (Array.isArray(value)) {
    return `[${value.map((entry) => stableStringify(entry)).join(",")}]`;
  }
  if (value && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>).sort(([a], [b]) => a.localeCompare(b));
    return `{${entries.map(([key, entry]) => `${JSON.stringify(key)}:${stableStringify(entry)}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

async function restoreUndoSnapshot(ctx: SnapshotContext, file: string): Promise<void> {
  const manifestPath = path.join(file, MANIFEST);
  if (!fs.existsSync(manifestPath)) {
    throw new SodaError({ sdMessage: "soda: undo snapshot is missing manifest.json." });
  }
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8")) as SnapshotManifest;
  if (manifest.kind !== "soda-undo-snapshot" || manifest.version !== SNAPSHOT_VERSION) {
    throw new SodaError({ sdMessage: "soda: undo snapshot format is not supported." });
  }

  const currentStreams = safeReadStreams(ctx.workspaceDir);
  replaceWorkspaceFiles(ctx.workspaceDir, file);
  const restoredStreams = safeReadStreams(ctx.workspaceDir);
  restoreStreamRefs(ctx.repoRoot, currentStreams, restoredStreams);
  restoreHead(ctx.repoRoot, manifest);
  restoreWorktreeFiles(ctx, file);
  restoreDeletedPendingFiles(ctx);
  await restoreSidequests(ctx, file);
}

function replaceWorkspaceFiles(workspaceDir: string, snapshotDir: string): void {
  if (fs.existsSync(workspaceDir)) {
    for (const entry of fs.readdirSync(workspaceDir, { withFileTypes: true })) {
      // Preserve everything the snapshot deliberately omits (repo identity, init
      // descriptor, interlock install, locks, derived state, undo bookkeeping).
      // Wiping an omitted entry would destroy it, since restore never re-creates it.
      if (NON_UNDOABLE_WORKSPACE_ENTRIES.has(entry.name)) {
        continue;
      }
      fs.rmSync(path.join(workspaceDir, entry.name), { recursive: true, force: true });
    }
  }
  const sourceRoot = path.join(snapshotDir, "workspace");
  for (const rel of listSnapshotFiles(sourceRoot)) {
    assertSafeArchivePath(rel);
    const dest = path.join(workspaceDir, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(path.join(sourceRoot, ...rel.split("/")), dest);
  }
}

function restoreWorktreeFiles(ctx: SnapshotContext, snapshotDir: string): void {
  if (ctx.repoRoot && fs.existsSync(path.join(ctx.repoRoot, ".git"))) {
    const head = readHeadDirect(ctx.repoRoot).sha;
    if (head) {
      const reset = pal.worktree.resetHard(head, ctx.repoRoot);
      if (reset.status !== 0) {
        throw new SodaError({ sdMessage: `soda: failed to reset worktree during undo: ${reset.stderr.trim()}` });
      }
    }
  }
  const sourceRoot = path.join(snapshotDir, "worktree");
  for (const rel of listSnapshotFiles(sourceRoot)) {
    assertSafeArchivePath(rel);
    const dest = path.join(ctx.repoRoot, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(path.join(sourceRoot, ...rel.split("/")), dest);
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
  const parsed = JSON.parse(fs.readFileSync(sidequests, "utf8")) as ReturnType<typeof readGlobalSidequests>;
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
  const entries: SnapshotEntry[] = [];
  const pending = readPending(workspaceDir, wtName);
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      if (file.action === "delete" || !fs.existsSync(file.workspacePath)) {
        continue;
      }
      const rel = path.relative(path.dirname(workspaceDir), file.workspacePath).split(path.sep).join("/");
      if (rel.startsWith("..") || path.isAbsolute(rel)) {
        continue;
      }
      entries.push({ name: `${WORKTREE_PREFIX}${rel}`, sourcePath: file.workspacePath });
    }
  }
  return entries;
}

function workspaceFiles(workspaceDir: string): string[] {
  const out: string[] = [];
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
      if (entry.isDirectory()) {
        walk(abs, rel);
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

function scopedSidequests(homeDir: string, repoRoot: string): ReturnType<typeof readGlobalSidequests> {
  const registry = readGlobalSidequests(homeDir);
  const sidequests = Object.fromEntries(
    Object.entries(registry.sidequests).filter(([, entry]) => path.resolve(entry.repoRoot) === path.resolve(repoRoot)),
  );
  return { version: registry.version, sidequests };
}

function mutateUndoHistory(workspaceDir: string, fn: (history: UndoHistory) => void): void {
  const history = readUndoHistory(workspaceDir);
  fn(history);
  writeUndoHistory(workspaceDir, history);
}

function writeUndoHistory(workspaceDir: string, history: UndoHistory): void {
  const p = undoHistoryPath(workspaceDir);
  fs.mkdirSync(path.dirname(p), { recursive: true });
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(history, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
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
