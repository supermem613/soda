import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { z } from "zod";
import { parseOwnershipCheckpoint, parseOwnershipTransition, type OwnershipCheckpoint } from "../chunks/checkpoint.js";
import { readOwnershipResolution } from "../chunks/store.js";
import { withLock } from "./locks.js";
import { ensureDir, pendingPath, statePath, worktreeDir } from "./paths.js";
import { DEFAULT_CL, isValidPendingClName, looksLikeCommitSha } from "../domain/types.js";
import { invalidPendingClName, SodaError } from "../errors.js";
import type { OpenedFile, PendingChangelist, PendingChangelistBlock, PendingState, PendingStateV3, WorkspaceState } from "../domain/types.js";

const openedFileSchema = z.object({
  workspacePath: z.string(),
  depotPath: z.string(),
  action: z.enum(["edit", "add", "delete", "branch", "integrate"]),
  type: z.string(),
  haveRev: z.string(),
  openedAt: z.string(),
  auto: z.boolean().optional(),
}).strict();
const changelistsSchema = z.record(z.object({
  description: z.string(),
  files: z.array(openedFileSchema),
  createdAt: z.string(),
  updatedAt: z.string(),
  blocks: z.array(z.object({ op: z.literal("submit"), reason: z.string().nullable().optional() }).strict()).optional(),
}).strict());
const pendingV3Schema = z.object({
  version: z.literal(3),
  changelists: changelistsSchema,
  ownership: z.record(z.unknown()).optional(),
  transition: z.unknown().optional(),
}).strict();

function invalidPendingState(store: string, issues: string[]): never {
  throw new SodaError({
    code: "PENDING_STATE_INVALID",
    sdMessage: `${store}: invalid pending state (${issues.join("; ")}).`,
    hint: "Run sd doctor. Restore the verified pending-state archive before retrying.",
    detail: { code: "PENDING_STATE_INVALID", store, issues },
  });
}

export function parsePendingV3<TUnparsed>(value: TUnparsed, store = "pending state"): PendingStateV3 {
  const envelope = z.object({ version: z.number().int() }).passthrough().safeParse(value);
  if (envelope.success && envelope.data.version !== 3) {
    const version = envelope.data.version;
    throw new SodaError({
      code: "PENDING_SCHEMA_UNSUPPORTED",
      sdMessage: `${store}: pending schema version ${version} is not supported.`,
      hint: version < 3
        ? "Run sd doctor fix to migrate existing work to default. Use only the upgraded Soda CLI after migration."
        : "Run sd doctor to inspect the state, then upgrade Soda to a version that supports it.",
      detail: { code: "PENDING_SCHEMA_UNSUPPORTED", store, version, currentVersion: 3 },
    });
  }
  const parsed = pendingV3Schema.safeParse(value);
  if (!parsed.success) {
    invalidPendingState(store, parsed.error.issues.map((issue) => `${issue.path.join(".")}: ${issue.message}`));
  }
  const data = parsed.data;
  const pending: PendingStateV3 = {
    version: 3,
    changelists: data.changelists,
  };
  if (data.ownership !== undefined) {
    pending.ownership = Object.fromEntries(Object.entries(data.ownership).map(([depotPath, checkpoint]) => [
      depotPath,
      parseOwnershipCheckpoint(checkpoint, `${store}:${depotPath}`),
    ]));
  }
  if (data.transition !== undefined) {
    pending.transition = parseOwnershipTransition(data.transition, `${store}:transition`);
  }
  const wholeFileOwners = new Map<string, string>();
  for (const [cl, change] of Object.entries(pending.changelists)) {
    for (const file of change.files) {
      if (pending.ownership !== undefined && Object.hasOwn(pending.ownership, file.depotPath)) {
        continue;
      }
      const owner = wholeFileOwners.get(file.depotPath);
      if (owner !== undefined && owner !== cl) {
        invalidPendingState(store, [
          `${file.depotPath} has multiple changelist owners but no ownership checkpoint`,
        ]);
      }
      wholeFileOwners.set(file.depotPath, cl);
    }
  }
  return pending;
}

export function withOwnershipCheckpoint(
  pending: PendingStateV3,
  depotPath: string,
  checkpoint: OwnershipCheckpoint,
): PendingStateV3 {
  const next = structuredClone(pending);
  const frame = parseOwnershipCheckpoint(checkpoint);
  const previousBlob = pending.ownership?.[depotPath]?.baseIdentity?.blob;
  const afterHaveRev = previousBlob !== undefined && frame.baseIdentity !== null && previousBlob !== frame.baseIdentity.blob
    ? frame.baseIdentity.blob : undefined;
  const opened = Object.values(next.changelists).flatMap((changelist) =>
    changelist.files.filter((file) => file.depotPath === depotPath));
  const file = opened.find((entry) => entry.auto !== true) ?? opened[0];
  if (file === undefined) {
    invalidPendingState("ownership after-state", [`no opened record for ${depotPath}`]);
  }
  for (const entry of opened) {
    if (normalizePath(entry.workspacePath) !== normalizePath(file.workspacePath) ||
      entry.action !== file.action || entry.type !== file.type || entry.haveRev !== file.haveRev) {
      invalidPendingState("ownership after-state", [`conflicting opened records for ${depotPath}`]);
    }
  }
  const owners = new Set(frame.kind === "unresolved-file" ? frame.claims.map((claim) => claim.cl) :
    frame.regions.flatMap((region) => region.kind === "edit" ? [region.cl] :
      region.kind === "unresolved" ? region.claims.map((claim) => claim.cl) : []));
  for (const owner of owners) {
    if (!isValidPendingClName(owner)) {
      throw invalidPendingClName(owner);
    }
    ensureChangelist(next, owner);
  }
  const now = new Date().toISOString();
  for (const [cl, changelist] of Object.entries(next.changelists)) {
    const before = changelist.files.length;
    let retained = false;
    let rebased = false;
    changelist.files = changelist.files.filter((entry) => {
      if (entry.depotPath !== depotPath) {
        return true;
      }
      if (!owners.has(cl) || retained) {
        return false;
      }
      retained = true;
      // Whole-file reverts must retain content consumed by earlier submits.
      if (afterHaveRev !== undefined && entry.haveRev !== afterHaveRev) {
        entry.haveRev = afterHaveRev;
        rebased = true;
      }
      return true;
    });
    if (owners.has(cl) && !retained) {
      changelist.files.push({ ...file, haveRev: afterHaveRev ?? file.haveRev, auto: false });
    }
    if (rebased || before !== changelist.files.length) {
      changelist.updatedAt = now;
    }
  }
  next.ownership ??= {};
  next.ownership[depotPath] = frame;
  return next;
}

export function resetPendingOwnershipToV3<TUnparsed>(value: TUnparsed, store = "pending state"): PendingStateV3 {
  const parsed = z.object({ version: z.number().int(), changelists: changelistsSchema }).passthrough().safeParse(value);
  if (!parsed.success) {
    invalidPendingState(store, parsed.error.issues.map((issue) => `${issue.path.join(".")}: ${issue.message}`));
  }
  if (parsed.data.version !== 1 && parsed.data.version !== 2) {
    return parsePendingV3(value, store);
  }
  return resetPendingChangelistOwnership(parsed.data.changelists, store);
}

export function resetPendingChangelistOwnership(
  changelists: PendingStateV3["changelists"],
  store = "pending state",
): PendingStateV3 {
  const pending: PendingStateV3 = { version: 3, changelists: structuredClone(changelists) };
  const files = new Map<string, OpenedFile>();
  const paths = new Map<string, string>();
  const blocks: PendingChangelistBlock[] = [...(pending.changelists[DEFAULT_CL]?.blocks ?? [])];
  for (const changelist of Object.values(pending.changelists)) {
    if (changelist.files.length > 0) {
      for (const block of changelist.blocks ?? []) {
        if (!blocks.some((existing) => existing.op === block.op && existing.reason === block.reason)) {
          blocks.push(block);
        }
      }
    }
    for (const opened of changelist.files) {
      const workspacePath = normalizePath(opened.workspacePath);
      const previousDepot = paths.get(workspacePath);
      const previous = files.get(opened.depotPath);
      if ((previousDepot !== undefined && previousDepot !== opened.depotPath) ||
        (previous && (normalizePath(previous.workspacePath) !== workspacePath ||
          previous.action !== opened.action || previous.type !== opened.type || previous.haveRev !== opened.haveRev))) {
        invalidPendingState(store, [`conflicting opened records for ${opened.workspacePath}`]);
      }
      paths.set(workspacePath, opened.depotPath);
      if (!previous || (previous.auto === true && opened.auto !== true)) {
        files.set(opened.depotPath, opened);
      }
    }
    changelist.files = [];
  }
  if (!pending.changelists[DEFAULT_CL]) {
    pending.changelists[DEFAULT_CL] = structuredClone(EMPTY_PENDING.changelists[DEFAULT_CL]);
  }
  pending.changelists[DEFAULT_CL].files = [...files.values()];
  if (blocks.length > 0) {
    pending.changelists[DEFAULT_CL].blocks = blocks;
  }
  return parsePendingV3(pending, store);
}

const EMPTY_PENDING: PendingState = {
  version: 3,
  changelists: {
    [DEFAULT_CL]: {
      description: "<created by soda; use 'sd change' to add description>",
      files: [],
      createdAt: new Date(0).toISOString(),
      updatedAt: new Date(0).toISOString(),
    },
  },
};

const EMPTY_STATE: WorkspaceState = {
  version: 1,
  lastKnownHEAD: null,
  lastReconcileAt: null,
};

export function readJsonStrict<T>(p: string, fallback: T): T {
  if (!fs.existsSync(p)) {
    return fallback;
  }
  let text: string;
  try {
    text = fs.readFileSync(p, "utf8");
  } catch (err) {
    throw new Error(
      `workspace file ${p} could not be read: ${(/* SAFETY: asserted as Error. */ err as Error).message}. ` +
        `Investigate before re-running; soda will not silently reset your pending state.`,
    );
  }
  try {
    return /* SAFETY: asserted as T. */ JSON.parse(text) as T;
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${(/* SAFETY: asserted as Error. */ err as Error).message}). ` +
        `Restore from backup or delete the file manually to reset; ` +
        `soda will not silently overwrite it.`,
    );
  }
}

/**
 * Lenient read used for workspace files that are bookkeeping caches (e.g.
 * state.json's lastKnownHEAD). If the file is corrupt we WARN to stderr and
 * fall back to the empty default — losing one reconcile bookmark is a small
 * cost compared to a user-facing crash on a derivable cache.
 *
 * Never use this for user-owned state (pending changelists, shelves): those
 * must fail loud.
 */
function readJsonLenient<T>(p: string, fallback: T): T {
  if (!fs.existsSync(p)) {
    return fallback;
  }
  try {
    return /* SAFETY: asserted as T. */ JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch (err) {
    process.stderr.write(
      `warning: workspace cache ${p} unreadable (${(/* SAFETY: asserted as Error. */ err as Error).message}); rebuilding.\n`,
    );
    return fallback;
  }
}

export function writeJsonAtomic<TUnparsed>(p: string, value: TUnparsed): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readPending(workspaceDir: string, wtName: string): PendingState {
  const p = pendingPath(workspaceDir, wtName);
  return resetPendingOwnershipToV3(readJsonStrict(p, structuredClone(EMPTY_PENDING)), p);
}

export interface PendingStaleOpenedDiagnostic {
  kind: "stale-opened";
  cl: string;
  depotPath: string;
  path: string;
  haveRev: string | null;
  issue: "missing-have-rev" | "invalid-have-rev";
  repairHint: string;
}

export function readPendingStaleOpenedDiagnostics(pending: PendingState, repoRoot: string): PendingStaleOpenedDiagnostic[] {
  const diagnostics: PendingStaleOpenedDiagnostic[] = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (file.auto === true) {
        continue;
      }
      const issue = diagnosePendingHaveRev(file.haveRev);
      if (!issue) {
        continue;
      }
      const pathRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
      diagnostics.push({
        kind: "stale-opened",
        cl,
        depotPath: file.depotPath,
        path: pathRel,
        haveRev: file.haveRev ?? null,
        issue,
        repairHint: issue === "missing-have-rev"
          ? "Repair this opened record by assigning it with sd assign -c <cl> <path> or restoring a valid have-revision."
          : "Repair this opened record by assigning it with sd assign -c <cl> <path> or restoring a valid have-revision (head or a blob id).",
      });
    }
  }
  return diagnostics.sort((left, right) => left.cl.localeCompare(right.cl) || left.path.localeCompare(right.path));
}

function diagnosePendingHaveRev(haveRev: string | undefined): PendingStaleOpenedDiagnostic["issue"] | null {
  if (haveRev === undefined || haveRev === null || haveRev === "") {
    return "missing-have-rev";
  }
  if (haveRev === "0" || haveRev === "head" || isBlobId(haveRev)) {
    return null;
  }
  return "invalid-have-rev";
}

function isBlobId(value: string): boolean {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}

export function readState(workspaceDir: string, wtName: string): WorkspaceState {
  return readJsonLenient<WorkspaceState>(statePath(workspaceDir, wtName), structuredClone(EMPTY_STATE));
}

export function assertNoOwnershipTransition(pending: PendingState): void {
  const transition = pending.transition;
  if (transition === undefined) {
    return;
  }
  const { operationId, command, args } = transition;
  throw new SodaError({
    code: "OWNERSHIP_RECOVERY_REQUIRED",
    sdMessage: `soda: ownership operation ${operationId} must be recovered first.`,
    hint: "Inspect sd recovery scan, then resume the recorded command before changing ownership.",
    detail: { code: "OWNERSHIP_RECOVERY_REQUIRED", operationId, command, args },
  });
}

export interface OwnershipAdoptionReplacement {
  checkpoint: OwnershipCheckpoint;
  workspacePath: string;
  action: OpenedFile["action"];
  haveRev: string;
  openedFile?: OpenedFile;
}

function ownershipAdoptionChanged(operationId: string, message: string): never {
  throw new SodaError({
    code: "OWNERSHIP_CHANGED",
    sdMessage: message,
    hint: "Keep the ownership transition and current work intact, then inspect recovery state before retrying.",
    detail: { code: "OWNERSHIP_CHANGED", operationId },
  });
}

const pendingFileErrorSchema = z.object({ code: z.string() }).passthrough();

function isMissingPendingFile(error: Error): boolean {
  const parsed = pendingFileErrorSchema.safeParse(error);
  return parsed.success && parsed.data.code === "ENOENT";
}

/**
 * The only pending writer authorized to consume an ownership transition after
 * recovery adoption. It compares the complete raw pending revision, changes
 * ownership for the named targets, and clears only that matching transition in
 * one atomic replacement. Ordinary mutation gates remain unchanged.
 */
export async function adoptPendingOwnership(
  workspaceDir: string,
  wtName: string,
  expectedRaw: Buffer,
  operationId: string,
  replacements: ReadonlyMap<string, OwnershipAdoptionReplacement>,
  verifySnapshot: () => void,
): Promise<PendingStateV3> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const file = pendingPath(workspaceDir, wtName);
    let raw: Buffer;
    try {
      raw = fs.readFileSync(file);
    } catch (error) {
      if (error instanceof Error && isMissingPendingFile(error)) {
        ownershipAdoptionChanged(operationId, "Pending state disappeared during ownership recovery adoption.");
      }
      throw error;
    }
    if (!raw.equals(expectedRaw)) {
      ownershipAdoptionChanged(operationId, "Pending state changed during ownership recovery adoption.");
    }
    const current = parsePendingV3(JSON.parse(raw.toString("utf8")), file);
    if (current.transition?.operationId !== operationId) {
      throw new SodaError({
        code: "OWNERSHIP_RECOVERY_REQUIRED",
        sdMessage: `soda: ownership operation ${operationId} changed before adoption.`,
        hint: "Inspect sd recovery scan and keep the current pending state intact.",
        detail: { code: "OWNERSHIP_RECOVERY_REQUIRED", operationId },
      });
    }
    verifySnapshot();

    let next = structuredClone(current);
    for (const [depotPath, replacement] of replacements) {
      const checkpoint = parseOwnershipCheckpoint(replacement.checkpoint);
      if (checkpoint.kind !== "unresolved-file") {
        invalidPendingState("ownership adoption", [`${depotPath}: recovery checkpoint is not file-wide unresolved`]);
      }
      const existing = Object.entries(next.changelists).flatMap(([cl, changelist]) =>
        changelist.files
          .filter((entry) => entry.depotPath === depotPath)
          .map((entry) => ({ cl, entry })));
      const template = existing.find(({ entry }) => entry.auto !== true)?.entry ??
        existing[0]?.entry ?? replacement.openedFile;
      if (template === undefined) {
        invalidPendingState("ownership adoption", [`${depotPath}: no opened-file template is available for its unresolved claims`]);
      }
      const now = new Date().toISOString();
      for (const changelist of Object.values(next.changelists)) {
        const before = changelist.files.length;
        changelist.files = changelist.files.filter((entry) => entry.depotPath !== depotPath);
        if (changelist.files.length !== before) {
          changelist.updatedAt = now;
        }
      }
      const firstOwner = checkpoint.claims[0]!.cl;
      if (!isValidPendingClName(firstOwner)) {
        throw invalidPendingClName(firstOwner);
      }
      ensureChangelist(next, firstOwner).files.push({
        ...structuredClone(template),
        workspacePath: replacement.workspacePath,
        depotPath,
        action: replacement.action,
        haveRev: replacement.haveRev,
        auto: false,
      });
      const normalized = withOwnershipCheckpoint(next, depotPath, checkpoint);
      next.changelists = normalized.changelists;
      next.ownership = normalized.ownership;
    }
    delete next.transition;
    writeJsonAtomic(file, next);
    return next;
  });
}

export async function mutatePending(
  workspaceDir: string,
  wtName: string,
  fn: (state: PendingState) => PendingState | void | Promise<PendingState | void>,
): Promise<PendingState> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readPending(workspaceDir, wtName);
    assertNoOwnershipTransition(cur);
    const next = (await fn(cur)) ?? cur;
    writeJsonAtomic(pendingPath(workspaceDir, wtName), next);
    return next;
  });
}

/**
 * Variant of mutatePending that skips the disk write when the mutation
 * callback reports nothing changed. Used by auto-discovery so a run with
 * no detected drift costs zero IO.
 */
export async function mutatePendingIfChanged(
  workspaceDir: string,
  wtName: string,
  fn: (state: PendingState) => boolean,
): Promise<PendingState> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readPending(workspaceDir, wtName);
    assertNoOwnershipTransition(cur);
    const changed = fn(cur);
    if (changed) {
      writeJsonAtomic(pendingPath(workspaceDir, wtName), cur);
    }
    return cur;
  });
}

export async function mutateState(
  workspaceDir: string,
  wtName: string,
  fn: (state: WorkspaceState) => WorkspaceState | void,
): Promise<WorkspaceState> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readState(workspaceDir, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(statePath(workspaceDir, wtName), next);
    return next;
  });
}

/**
 * Look up which CL a given workspace path is opened in, if any.
 * Returns null if not opened.
 */
export function findOpenedFile(
  pending: PendingState,
  workspacePath: string,
): { cl: string; file: OpenedFile } | null {
  const normalized = normalizePath(workspacePath);
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (normalizePath(file.workspacePath) === normalized) {
        return { cl, file };
      }
    }
  }
  return null;
}

export function fileVisibleForChangelist(
  pending: PendingState,
  repoRoot: string,
  cl: string,
  file: Pick<OpenedFile, "workspacePath" | "depotPath" | "action" | "type">,
): boolean {
  if (pending.ownership?.[file.depotPath] === undefined) {
    return true;
  }
  if (file.action !== "edit" || file.type !== "text") {
    return true;
  }
  if (!fs.existsSync(file.workspacePath)) {
    return true;
  }
  const resolution = readOwnershipResolution(repoRoot, file.depotPath);
  if (resolution.regions === null) {
    return true;
  }
  return resolution.regions.some((region) => region.kind === "edit" ? region.cl === cl :
    region.kind === "unresolved" && region.claims.some((claim) => claim.cl === cl));
}

export function fileHasVisibleChunksForChangelist(
  pending: PendingState,
  repoRoot: string,
  cl: string,
  file: Pick<OpenedFile, "workspacePath" | "depotPath" | "action" | "type">,
): boolean {
  if (pending.ownership?.[file.depotPath] === undefined) {
    return false;
  }
  return fileVisibleForChangelist(pending, repoRoot, cl, file);
}

export function pendingRecordBlocksDefaultDiscovery(
  pending: PendingState,
  repoRoot: string,
  cl: string,
  file: Pick<OpenedFile, "workspacePath" | "depotPath" | "action" | "type">,
): boolean {
  if (cl === DEFAULT_CL) {
    return true;
  }
  return file.action !== "edit" ||
    file.type !== "text" ||
    !fileHasVisibleChunksForChangelist(pending, repoRoot, DEFAULT_CL, file);
}

export function normalizePath(p: string): string {
  // Unicode NFC so café (NFC) and café (NFD) compare equal. Case-insensitive
  // on Windows; case-sensitive elsewhere. Always forward-slash.
  const canonical = p.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}

export function pruneEmptyNamedChangelists(pending: PendingState): void {
  const claimed = new Set(Object.values(pending.ownership ?? {}).flatMap((checkpoint) =>
    checkpoint.kind === "unresolved-file" ? checkpoint.claims.map((claim) => claim.cl) :
      checkpoint.regions.flatMap((region) => region.kind === "edit" ? [region.cl] :
        region.kind === "unresolved" ? region.claims.map((claim) => claim.cl) : [])));
  const toDelete = Object.entries(pending.changelists)
    .filter(([cl, ch]) => cl !== DEFAULT_CL && ch.files.length === 0 && !claimed.has(cl))
    .map(([cl]) => cl);
  for (const cl of toDelete) {
    delete pending.changelists[cl];
  }
}

export function drainPendingChangelist(pending: PendingState, cl: string, depotPaths: Iterable<string>): void {
  const ch = pending.changelists[cl];
  if (!ch) {
    return;
  }
  const remove = new Set(depotPaths);
  const before = ch.files.length;
  ch.files = ch.files.filter((file) => !remove.has(file.depotPath));
  if (ch.files.length !== before) {
    ch.updatedAt = new Date().toISOString();
  }
  pruneEmptyNamedChangelists(pending);
}

export function ensureChangelist(pending: Pick<PendingState, "changelists">, cl: string): PendingChangelist {
  // Structural invariant: a pending CL can never be commit-sha shaped, or it
  // would collide with a submitted change id in the namespace pack/apply treat
  // as disjoint. This is the single chokepoint every mint path flows through,
  // so the guard here holds even if a future caller forgets the boundary check.
  if (looksLikeCommitSha(cl)) {
    throw invalidPendingClName(cl);
  }
  if (!pending.changelists[cl]) {
    const now = new Date().toISOString();
    pending.changelists[cl] = {
      description: "",
      files: [],
      createdAt: now,
      updatedAt: now,
    };
  }
  return pending.changelists[cl];
}
