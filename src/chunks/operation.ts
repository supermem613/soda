import { createHash } from "node:crypto";
import { isDeepStrictEqual } from "node:util";
import path from "node:path";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";
import { isValidPendingClName, type OpenedFile, type PendingStateV3 } from "../domain/types.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { revParse } from "../git/plumbing.js";
import { fs } from "../platform/hostFs.js";
import {
  normalizePath,
  parsePendingV3,
  resetPendingOwnershipToV3,
  readPending,
  withOwnershipCheckpoint,
  writeJsonAtomic,
} from "../workspace/pending.js";
import { pendingPath, worktreeDir } from "../workspace/paths.js";
import { withLock } from "../workspace/locks.js";
import {
  parseOwnershipCheckpoint,
  parseOwnershipTransition,
  type OwnershipCheckpoint,
  type OwnershipTransition,
  type OwnershipTransitionFile,
} from "./checkpoint.js";
import { prepareOwnershipTransition, type OwnershipTransitionPreparation } from "./transition.js";
import { ownershipWorkDigest } from "./workDigest.js";

export interface OwnershipOperationContext {
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
}

export interface OwnershipOperationIdentity {
  operationId: string;
  command: string;
  args: string[];
}

export type OwnershipIndexRefresh = (transition: OwnershipTransition) => void | Promise<void>;

type PendingSnapshot = { pending: PendingStateV3; raw: Buffer; file: string };
type PreparedFile = { record: OwnershipTransitionFile; target: string; before: Buffer | null; after: Buffer | null };

function hash(bytes: Buffer | string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

export function ownershipPendingRevision(pending: PendingStateV3): string {
  const stable = structuredClone(pending);
  delete stable.transition;
  return hash(JSON.stringify(stable));
}

export function readOwnershipWorkImage(ctx: OwnershipOperationContext, relative: string): Buffer | null {
  return currentBytes(ctx, relative, containedTarget(ctx, relative));
}

function readPendingSnapshot(ctx: OwnershipOperationContext): PendingSnapshot {
  const file = pendingPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(file)) {
    return { pending: readPending(ctx.workspaceDir, ctx.wtName), raw: Buffer.alloc(0), file };
  }
  const raw = fs.readFileSync(file);
  const pending = resetPendingOwnershipToV3(JSON.parse(raw.toString("utf8")), file);
  return { pending, raw, file };
}

function recoveryError(
  transition: Pick<OwnershipTransition, "operationId" | "command" | "args">,
  message: string,
  extra: JsonObject = {},
): SodaError {
  return new SodaError({
    code: "OWNERSHIP_RECOVERY_REQUIRED",
    sdMessage: message,
    hint: "Keep pending state and all worktree files intact, then resume the recorded ownership operation.",
    detail: {
      code: "OWNERSHIP_RECOVERY_REQUIRED",
      operationId: transition.operationId,
      command: transition.command,
      args: transition.args,
      ...extra,
    },
  });
}

function ownershipChanged(message: string, extra: JsonObject = {}): SodaError {
  return new SodaError({
    code: "OWNERSHIP_CHANGED",
    sdMessage: message,
    hint: "Read the current pending state and file contents before preparing the operation again.",
    detail: { code: "OWNERSHIP_CHANGED", ...extra },
  });
}

function invalidOperation(message: string, extra: JsonObject = {}): SodaError {
  return new SodaError({
    code: "OWNERSHIP_TRANSITION_INVALID",
    sdMessage: message,
    detail: { code: "OWNERSHIP_TRANSITION_INVALID", ...extra },
  });
}

function nodeErrorCode(error: Error): string | undefined {
  if (!isObjectOrNull(error) || error === null || !("code" in error)) {
    return undefined;
  }
  const code = error.code;
  return isRuntimeString(code) ? code : undefined;
}

function isWithin(root: string, target: string): boolean {
  const relative = path.relative(root, target);
  return relative !== "" && relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
}

type LstatStats = Exclude<ReturnType<typeof fs.lstatSync>, undefined>;

function lstatOrNull(target: string): LstatStats | null {
  try {
    return fs.lstatSync(target);
  } catch (error) {
    if (error instanceof Error && nodeErrorCode(error) === "ENOENT") {
      return null;
    }
    throw error;
  }
}

interface InspectedTarget {
  target: string;
  targetStat: LstatStats | null;
  missingParents: string[];
}

function inspectTarget(ctx: OwnershipOperationContext, relative: string, metadataOnly = false): InspectedTarget {
  const root = path.resolve(ctx.repoRoot);
  const target = path.resolve(root, ...relative.split(/[\\/]/));
  if (!isWithin(root, target)) {
    throw invalidOperation(`Ownership target ${relative} is outside the worktree.`, { path: relative });
  }
  const rootStat = lstatOrNull(root);
  if (rootStat === null || rootStat.isSymbolicLink() || !rootStat.isDirectory()) {
    throw invalidOperation("The ownership worktree root is missing, linked, or not a directory.", { path: relative });
  }
  const components = path.relative(root, target).split(path.sep);
  let current = root;
  const missingParents: string[] = [];
  for (let index = 0; index < components.length; index += 1) {
    current = path.join(current, components[index]!);
    const stat = lstatOrNull(current);
    const isTarget = index === components.length - 1;
    if (stat === null) {
      if (isTarget) {
        return { target, targetStat: null, missingParents };
      }
      for (let parent = index; parent < components.length - 1; parent += 1) {
        missingParents.push(path.join(root, ...components.slice(0, parent + 1)));
      }
      return { target, targetStat: null, missingParents };
    }
    if (isTarget && metadataOnly && (stat.isSymbolicLink() || stat.isDirectory())) {
      return { target, targetStat: stat, missingParents };
    }
    if (stat.isSymbolicLink()) {
      throw invalidOperation(`Ownership target ${relative} traverses a symbolic link or junction.`, { path: relative });
    }
    if (isTarget) {
      if (!stat.isFile()) {
        throw invalidOperation(`Ownership target ${relative} is not a regular file.`, { path: relative });
      }
      return { target, targetStat: stat, missingParents };
    }
    if (!stat.isDirectory()) {
      throw invalidOperation(`Ownership target ${relative} has a non-directory ancestor.`, { path: relative });
    }
  }
  throw invalidOperation(`Ownership target ${relative} is invalid.`, { path: relative });
}

function containedTarget(ctx: OwnershipOperationContext, relative: string): string {
  return inspectTarget(ctx, relative).target;
}

// Index-only effects can inspect a nonregular leaf, but cannot follow it or change its work image.
function isIndexOnly(file: OwnershipTransitionFile): boolean {
  return file.index !== undefined && file.write === undefined &&
    file.beforeCheckpoint === null && file.afterCheckpoint === null;
}

function transitionTarget(ctx: OwnershipOperationContext, file: OwnershipTransitionFile): string {
  return inspectTarget(ctx, file.path, isIndexOnly(file)).target;
}

function currentBytes(ctx: OwnershipOperationContext, relative: string, target: string): Buffer | null {
  const first = inspectTarget(ctx, relative);
  if (first.target !== target || first.targetStat === null) {
    return null;
  }
  const bytes = fs.readFileSync(target);
  const reopened = inspectTarget(ctx, relative);
  if (reopened.target !== target || reopened.targetStat === null) {
    throw invalidOperation(`Ownership target ${relative} changed type while being read.`, { path: relative });
  }
  return bytes;
}

async function currentWorkDigest(ctx: OwnershipOperationContext, file: OwnershipTransitionFile, target: string): Promise<string | null> {
  const metadataOnly = isIndexOnly(file);
  const first = inspectTarget(ctx, file.path, metadataOnly);
  if (first.target !== target || first.targetStat === null) {
    return null;
  }
  const digest = await ownershipWorkDigest(target, metadataOnly);
  const reopened = inspectTarget(ctx, file.path, metadataOnly);
  if (reopened.target !== target || reopened.targetStat === null) {
    throw invalidOperation(`Ownership target ${file.path} changed type while being read.`, { path: file.path });
  }
  return digest;
}

function bytesDigest(bytes: Buffer | null): string | null {
  return bytes === null ? null : hash(bytes);
}

function checkpointOwners(checkpoint: OwnershipCheckpoint | null): string[] {
  if (checkpoint === null) {
    return [];
  }
  const owners = checkpoint.kind === "unresolved-file"
    ? checkpoint.claims.map((claim) => claim.cl)
    : checkpoint.regions.flatMap((region) => region.kind === "edit" ? [region.cl]
      : region.kind === "unresolved" ? region.claims.map((claim) => claim.cl) : []);
  return [...new Set(owners)].sort();
}

function sameNames(left: string[], right: string[]): boolean {
  if (new Set(left).size !== left.length || new Set(right).size !== right.length) {
    return false;
  }
  const a = [...left].sort();
  const b = [...right].sort();
  return a.length === b.length && a.every((value, index) => value === b[index]);
}

function openedFor(pending: PendingStateV3, depotPath: string): Array<{ cl: string; file: OpenedFile }> {
  return Object.entries(pending.changelists).flatMap(([cl, changelist]) =>
    changelist.files.filter((file) => file.depotPath === depotPath).map((file) => ({ cl, file })));
}

function decodeCheckpoint(file: OwnershipTransitionFile, checkpoint: OwnershipTransitionFile["beforeCheckpoint"]): OwnershipCheckpoint | null {
  if (checkpoint === null) {
    return null;
  }
  const decode = (digest: string | null): string | null => {
    if (digest === null) {
      return null;
    }
    const base64 = file.images[digest];
    if (base64 === undefined) {
      throw invalidOperation(`Transition ${file.path} is missing checkpoint image ${digest}.`);
    }
    return base64;
  };
  return parseOwnershipCheckpoint({
    ...checkpoint,
    base: decode(checkpoint.base),
    work: decode(checkpoint.work),
  }, `ownership operation:${file.path}`);
}

function targetMetadata(pending: PendingStateV3, file: OwnershipTransitionFile, target: string): void {
  const records = openedFor(pending, file.depotPath);
  const targetKey = normalizePath(target);
  for (const changelist of Object.values(pending.changelists)) {
    for (const other of changelist.files) {
      if (normalizePath(other.workspacePath) === targetKey && other.depotPath !== file.depotPath) {
        throw invalidOperation(`Ownership path ${file.path} is also opened as ${other.depotPath}.`, { path: file.path });
      }
    }
  }
  const selected = records.find((record) => record.file.auto !== true) ?? records[0];
  if (selected !== undefined) {
    for (const record of records) {
      if (normalizePath(record.file.workspacePath) !== targetKey ||
        record.file.action !== selected.file.action || record.file.type !== selected.file.type ||
        record.file.haveRev !== selected.file.haveRev) {
        throw invalidOperation(`Conflicting opened records for ${file.depotPath}.`, { path: file.path });
      }
    }
  }
  const actualOwners = records.map((record) => record.cl);
  if (!sameNames(actualOwners, file.beforeOwners)) {
    throw invalidOperation(`Recorded before owners do not match pending metadata for ${file.depotPath}.`, {
      path: file.path, recordedOwners: file.beforeOwners, actualOwners,
    });
  }
  if (file.afterFile !== undefined) {
    if (file.afterFile.depotPath !== file.depotPath ||
      normalizePath(file.afterFile.workspacePath) !== targetKey ||
      file.beforeOwners.length !== 0 || file.afterOwners.length === 0) {
      throw invalidOperation(`Recorded after-file metadata does not describe a newly opened ${file.depotPath}.`, {
        path: file.path,
      });
    }
  }
  const afterTemplate = selected?.file ?? file.afterFile;
  if (file.afterOwners.length > 0 && afterTemplate === undefined) {
    throw invalidOperation(`No recorded opened-file template exists for ${file.depotPath}.`, { path: file.path });
  }
}

function validateAfterChangelists(pending: PendingStateV3, transition: OwnershipTransition): void {
  for (const name of Object.keys(transition.operation?.afterChangelists ?? {})) {
    if (!isValidPendingClName(name)) {
      throw invalidPendingClName(name);
    }
  }
  for (const file of transition.files) {
    for (const owner of file.afterOwners) {
      if (!isValidPendingClName(owner)) {
        throw invalidPendingClName(owner);
      }
      if (pending.changelists[owner] === undefined &&
        transition.operation?.afterChangelists?.[owner] === undefined) {
        throw invalidOperation(`Missing recorded changelist metadata for new owner ${owner}.`, {
          operationId: transition.operationId, owner, path: file.path,
        });
      }
    }
  }
}

function validateCheckpoints(pending: PendingStateV3, transition: OwnershipTransition): void {
  for (const file of transition.files) {
    const before = decodeCheckpoint(file, file.beforeCheckpoint);
    const after = decodeCheckpoint(file, file.afterCheckpoint);
    const stored = pending.ownership?.[file.depotPath] ?? null;
    if (!isDeepStrictEqual(before, stored)) {
      throw invalidOperation(`Recorded before checkpoint does not match pending ownership for ${file.depotPath}.`, {
        path: file.path,
      });
    }
    if (before !== null && !sameNames(file.beforeOwners, checkpointOwners(before))) {
      throw invalidOperation(`Before owner membership disagrees with checkpoint candidates for ${file.depotPath}.`, {
        path: file.path,
      });
    }
    if (after !== null && !sameNames(file.afterOwners, checkpointOwners(after))) {
      throw invalidOperation(`After owner membership disagrees with checkpoint candidates for ${file.depotPath}.`, {
        path: file.path,
      });
    }
  }
}

async function validateTargetState(
  ctx: OwnershipOperationContext,
  pending: PendingStateV3,
  transition: OwnershipTransition,
  allowSubmittedWorkDrift: boolean,
): Promise<PreparedFile[]> {
  const prepared: PreparedFile[] = [];
  for (const file of transition.files) {
    let target: string;
    try {
      target = transitionTarget(ctx, file);
      targetMetadata(pending, file, target);
    } catch (error) {
      throw recoveryError(transition, `Ownership target ${file.path} is not safe to inspect.`, {
        path: file.path, cause: error instanceof Error ? error.message : String(error),
      });
    }
    const beforeCheckpoint = decodeCheckpoint(file, file.beforeCheckpoint);
    const afterCheckpoint = decodeCheckpoint(file, file.afterCheckpoint);
    if (!isDeepStrictEqual(beforeCheckpoint, pending.ownership?.[file.depotPath] ?? null)) {
      throw recoveryError(transition, `Pending ownership metadata drifted for ${file.depotPath}.`, { path: file.path });
    }
    if (file.afterCheckpoint !== null && afterCheckpoint === null) {
      throw invalidOperation(`Invalid after checkpoint for ${file.path}.`);
    }
    const before = file.write?.before === null || file.write?.before === undefined
      ? null
      : Buffer.from(file.images[file.write.before]!, "base64");
    const after = file.write?.after === null || file.write?.after === undefined
      ? null
      : Buffer.from(file.images[file.write.after]!, "base64");
    if (!allowSubmittedWorkDrift) {
      let currentDigest: string | null;
      try {
        currentDigest = file.write === undefined
          ? await currentWorkDigest(ctx, file, target)
          : bytesDigest(currentBytes(ctx, file.path, target));
      } catch (error) {
        throw recoveryError(transition, `Ownership target ${file.path} changed type during preflight.`, {
          path: file.path, cause: error instanceof Error ? error.message : String(error),
        });
      }
      if (file.write === undefined) {
        if (currentDigest !== file.workBefore) {
          throw recoveryError(transition, `Observed work image changed for ${file.path}.`, { path: file.path });
        }
      } else if (currentDigest !== file.write.before && currentDigest !== file.write.after) {
        throw recoveryError(transition, `Work image for ${file.path} is neither the recorded before nor after image.`, {
          path: file.path,
          before: file.write.before,
          after: file.write.after,
          current: currentDigest,
        });
      }
    }
    prepared.push({ record: file, target, before, after });
  }
  return prepared;
}

function recordedRefValue(ctx: OwnershipOperationContext, ref: OwnershipTransition["refs"][number]): string | null {
  if (ref.kind === "detached-head") {
    const head = readHeadDirect(ctx.repoRoot);
    return head.ref === null ? head.sha : `symbolic:${head.ref}`;
  }
  return revParse(ref.name, ctx.repoRoot);
}

function validateHeadIdentity(
  ctx: OwnershipOperationContext,
  transition: OwnershipTransition,
  currentRefs: Map<string, string | null>,
): void {
  const current = readHeadDirect(ctx.repoRoot);
  if (current.ref !== transition.head.ref) {
    throw recoveryError(transition, "HEAD no longer has the recorded detached/ref identity.", {
      expectedHead: transition.head, currentHead: { sha: current.sha, ref: current.ref },
    });
  }
  const allowed = new Set<string | null>([transition.head.sha]);
  const headRef = transition.refs.find((ref) => ref.kind === "detached-head"
    ? transition.head.ref === null
    : ref.name === transition.head.ref);
  if (headRef !== undefined) {
    allowed.add(headRef.before);
    allowed.add(headRef.after);
  }
  if (current.sha !== null && currentRefs.has(transition.head.ref ?? "HEAD")) {
    allowed.add(currentRefs.get(transition.head.ref ?? "HEAD") ?? null);
  }
  if (!allowed.has(current.sha)) {
    throw recoveryError(transition, "HEAD no longer matches the recorded before/after identity.", {
      expectedHead: transition.head, currentHead: { sha: current.sha, ref: current.ref },
    });
  }
}

function validateRefs(
  ctx: OwnershipOperationContext,
  transition: OwnershipTransition,
): Map<string, string | null> {
  const currentRefs = new Map<string, string | null>();
  for (const ref of transition.refs) {
    const current = recordedRefValue(ctx, ref);
    if (current !== ref.before && current !== ref.after) {
      throw recoveryError(transition, `Recorded ref ${ref.name} is neither at its before nor after value.`, {
        ref: ref.name, before: ref.before, after: ref.after, current,
      });
    }
    currentRefs.set(ref.kind === "detached-head" ? "HEAD" : ref.name, current);
  }
  validateHeadIdentity(ctx, transition, currentRefs);
  return currentRefs;
}

function isSubmittedCommit(transition: OwnershipTransition, refs: Map<string, string | null>): boolean {
  return transition.command === "submit" && transition.refs.length > 0 &&
    transition.refs.every((ref) => ref.after !== null &&
      refs.get(ref.kind === "detached-head" ? "HEAD" : ref.name) === ref.after);
}

function stageErrorForTarget(transition: OwnershipTransition, file: OwnershipTransitionFile, current: string | null): SodaError {
  return ownershipChanged(`Work image for ${file.path} changed before ownership staging.`, {
    operationId: transition.operationId,
    path: file.path,
    expected: file.write?.before ?? file.workBefore,
    current,
  });
}

async function validateStageState(ctx: OwnershipOperationContext, pending: PendingStateV3, transition: OwnershipTransition): Promise<void> {
  validateAfterChangelists(pending, transition);
  validateCheckpoints(pending, transition);
  for (const file of transition.files) {
    const target = transitionTarget(ctx, file);
    targetMetadata(pending, file, target);
    const currentDigest = file.write === undefined
      ? await currentWorkDigest(ctx, file, target)
      : bytesDigest(currentBytes(ctx, file.path, target));
    const expected = file.write?.before ?? file.workBefore;
    if (currentDigest !== expected) {
      throw stageErrorForTarget(transition, file, currentDigest);
    }
  }
  for (const ref of transition.refs) {
    const current = recordedRefValue(ctx, ref);
    if (current !== ref.before) {
      throw ownershipChanged(`Ref ${ref.name} changed before ownership staging.`, {
        operationId: transition.operationId, ref: ref.name, expected: ref.before, current,
      });
    }
  }
  const head = readHeadDirect(ctx.repoRoot);
  if (head.sha !== transition.head.sha || head.ref !== transition.head.ref) {
    throw ownershipChanged("HEAD changed before ownership staging.", {
      operationId: transition.operationId,
      expectedHead: transition.head,
      currentHead: { sha: head.sha, ref: head.ref },
    });
  }
}

export function readOwnershipOperation(ctx: OwnershipOperationContext): OwnershipTransition | null {
  return readPendingSnapshot(ctx).pending.transition ?? null;
}

export async function stageOwnershipOperation(
  ctx: OwnershipOperationContext,
  request: OwnershipTransitionPreparation,
): Promise<OwnershipTransition> {
  return withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), async () => {
    const snapshot = readPendingSnapshot(ctx);
    const active = snapshot.pending.transition;
    if (active !== undefined) {
      throw recoveryError(active, `Ownership operation ${active.operationId} must be resumed before staging another operation.`);
    }
    const sourcePending = hash(snapshot.raw);
    if (sourcePending !== request.sourcePending) {
      throw ownershipChanged("Pending state changed before ownership operation staging.", {
        expectedSourcePending: request.sourcePending, currentSourcePending: sourcePending,
      });
    }
    const stagedPending = ownershipPendingRevision(snapshot.pending);
    if (request.stagedPending !== stagedPending) {
      throw ownershipChanged("Pending metadata revision changed before ownership operation staging.", {
        expectedStagedPending: request.stagedPending, currentStagedPending: stagedPending,
      });
    }
    const transition = prepareOwnershipTransition(request);
    await validateStageState(ctx, snapshot.pending, transition);
    const next = structuredClone(snapshot.pending);
    next.transition = transition;
    writeJsonAtomic(snapshot.file, next);
    return transition;
  });
}

function applyChangelistDeltas(pending: PendingStateV3, transition: OwnershipTransition): void {
  for (const [name, metadata] of Object.entries(transition.operation?.afterChangelists ?? {})) {
    const files = pending.changelists[name]?.files ?? [];
    pending.changelists[name] = { ...structuredClone(metadata), files };
  }
}

function addRecordedAfterFile(
  pending: PendingStateV3,
  file: OwnershipTransitionFile,
  target: string,
): void {
  if (file.afterFile === undefined) {
    return;
  }
  if (normalizePath(file.afterFile.workspacePath) !== normalizePath(target) ||
    file.afterFile.depotPath !== file.depotPath) {
    throw invalidOperation(`Recorded after-file does not match ${file.path}.`, { path: file.path });
  }
  const entries = openedFor(pending, file.depotPath);
  if (entries.length > 0) {
    return;
  }
  if (file.afterOwners.length === 0) {
    return;
  }
  const firstOwner = file.afterOwners[0]!;
  const changelist = pending.changelists[firstOwner];
  if (changelist === undefined) {
    throw invalidOperation(`Missing recorded after-changelist ${firstOwner}.`, { path: file.path });
  }
  changelist.files.push(structuredClone(file.afterFile));
}

function restoreChangelistMetadata(
  pending: PendingStateV3,
  metadata: PendingStateV3["changelists"],
  changed: ReadonlySet<string>,
): void {
  for (const [name, previous] of Object.entries(metadata)) {
    if (changed.has(name) || pending.changelists[name] === undefined) {
      continue;
    }
    const current = pending.changelists[name]!;
    current.description = previous.description;
    current.createdAt = previous.createdAt;
    current.updatedAt = previous.updatedAt;
    if (previous.blocks === undefined) {
      delete current.blocks;
    } else {
      current.blocks = structuredClone(previous.blocks);
    }
  }
}

function installCheckpoint(
  pending: PendingStateV3,
  transition: OwnershipTransition,
  file: OwnershipTransitionFile,
  target: string,
): void {
  const after = decodeCheckpoint(file, file.afterCheckpoint);
  if (after === null) {
    if (pending.ownership !== undefined) {
      delete pending.ownership[file.depotPath];
      if (Object.keys(pending.ownership).length === 0) {
        delete pending.ownership;
      }
    }
    const template = openedFor(pending, file.depotPath).find((entry) => entry.file.auto !== true)?.file ??
      openedFor(pending, file.depotPath)[0]?.file ?? file.afterFile;
    if (file.afterOwners.length > 0 && template === undefined) {
      throw recoveryError(transition, `No recorded opened-file template exists for ${file.depotPath}.`, { path: file.path });
    }
    for (const [name, changelist] of Object.entries(pending.changelists)) {
      const existing = changelist.files.filter((entry) => entry.depotPath === file.depotPath);
      changelist.files = changelist.files.filter((entry) => entry.depotPath !== file.depotPath);
      if (!file.afterOwners.includes(name)) {
        continue;
      }
      changelist.files.push(structuredClone(existing[0] ??
        (file.afterFile !== undefined ? file.afterFile : { ...template!, auto: false })));
    }
    for (const owner of file.afterOwners) {
      if (pending.changelists[owner] === undefined) {
        throw recoveryError(transition, `Missing recorded changelist ${owner} for ${file.depotPath}.`, {
          path: file.path, owner,
        });
      }
      if (!pending.changelists[owner]!.files.some((entry) => entry.depotPath === file.depotPath)) {
        pending.changelists[owner]!.files.push(structuredClone(file.afterFile ?? { ...template!, auto: false }));
      }
    }
    return;
  }

  if (file.afterOwners.length === 0 && openedFor(pending, file.depotPath).length === 0) {
    pending.ownership ??= {};
    pending.ownership[file.depotPath] = after;
    return;
  }
  addRecordedAfterFile(pending, file, target);
  const originalMetadata = structuredClone(pending.changelists);
  const deltas = transition.operation?.afterChangelists ?? {};
  const next = withOwnershipCheckpoint(pending, file.depotPath, after);
  pending.changelists = next.changelists;
  pending.ownership = next.ownership;
  restoreChangelistMetadata(pending, originalMetadata, new Set(Object.keys(deltas)));
}

async function finalizeMetadata(ctx: OwnershipOperationContext, transition: OwnershipTransition): Promise<void> {
  await withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), async () => {
    const snapshot = readPendingSnapshot(ctx);
    const current = snapshot.pending.transition;
    if (current === undefined || !isDeepStrictEqual(current, transition)) {
      throw recoveryError(transition, "The staged ownership operation changed before metadata finalization.");
    }
    const revision = ownershipPendingRevision(snapshot.pending);
    if (revision !== transition.stagedPending) {
      throw recoveryError(transition, "Pending metadata drifted before ownership finalization.", {
        expectedStagedPending: transition.stagedPending, currentStagedPending: revision,
      });
    }
    writeJsonAtomic(snapshot.file, ownershipOperationAfterPending(ctx, snapshot.pending, transition));
  });
}

export function ownershipOperationAfterPending(
  ctx: OwnershipOperationContext,
  pending: PendingStateV3,
  transition: OwnershipTransition,
): PendingStateV3 {
  const next = structuredClone(pending);
  delete next.transition;
  applyChangelistDeltas(next, transition);
  for (const file of transition.files) {
    installCheckpoint(next, transition, file, transitionTarget(ctx, file));
  }
  return parsePendingV3(next);
}

function changedSideError(transition: OwnershipTransition, file: PreparedFile, current: Buffer | null): SodaError {
  return recoveryError(transition, `Work image for ${file.record.path} changed before its prepared write.`, {
    path: file.record.path,
    before: file.record.write?.before ?? null,
    after: file.record.write?.after ?? null,
    current: bytesDigest(current),
  });
}

function ensurePreparedParents(
  ctx: OwnershipOperationContext,
  transition: OwnershipTransition,
  file: PreparedFile,
): void {
  let inspected = inspectTarget(ctx, file.record.path);
  if (inspected.missingParents.length === 0) {
    return;
  }
  if (file.record.write?.before !== null || file.after === null) {
    throw recoveryError(transition, `Missing parent directories cannot be created for prepared target ${file.record.path}.`, {
      path: file.record.path,
    });
  }
  for (const directory of inspected.missingParents) {
    inspected = inspectTarget(ctx, file.record.path);
    if (inspected.missingParents[0] !== directory) {
      throw new Error(`parent ancestry changed before creating ${directory}`);
    }
    try {
      fs.mkdirSync(directory);
    } catch (error) {
        if (!(error instanceof Error) || nodeErrorCode(error) !== "EEXIST") {
        throw error;
      }
    }
    const created = lstatOrNull(directory);
    if (created === null || created.isSymbolicLink() || !created.isDirectory()) {
      throw new Error(`created parent ${directory} is not a real directory`);
    }
    inspectTarget(ctx, file.record.path);
  }
}

function writePreparedFile(ctx: OwnershipOperationContext, transition: OwnershipTransition, file: PreparedFile): void {
  if (file.after !== null) {
    ensurePreparedParents(ctx, transition, file);
  }
  let current = currentBytes(ctx, file.record.path, file.target);
  let currentDigest = bytesDigest(current);
  if (currentDigest === file.record.write?.after) {
    return;
  }
  if (currentDigest !== file.record.write?.before) {
    throw changedSideError(transition, file, current);
  }
  // Repeat the component/type and image check immediately before the filesystem effect.
  current = currentBytes(ctx, file.record.path, file.target);
  currentDigest = bytesDigest(current);
  if (currentDigest === file.record.write?.after) {
    return;
  }
  if (currentDigest !== file.record.write?.before) {
    throw changedSideError(transition, file, current);
  }
  if (file.after === null) {
    fs.unlinkSync(file.target);
  } else {
    fs.writeFileSync(file.target, file.after);
  }
  const reopened = currentBytes(ctx, file.record.path, file.target);
  if (bytesDigest(reopened) !== file.record.write?.after ||
    (reopened === null) !== (file.after === null) ||
    (reopened !== null && file.after !== null && !reopened.equals(file.after))) {
    throw new Error(`reopened work image for ${file.record.path} does not match its prepared after image`);
  }
}

interface WritePathDisposition {
  completed: string[];
  pending: string[];
}

function classifyWritePaths(ctx: OwnershipOperationContext, files: PreparedFile[]): WritePathDisposition {
  const completed: string[] = [];
  const pending: string[] = [];
  for (const file of files) {
    if (file.record.write === undefined) {
      continue;
    }
    try {
      if (bytesDigest(currentBytes(ctx, file.record.path, file.target)) === file.record.write.after) {
        completed.push(file.record.path);
      } else {
        pending.push(file.record.path);
      }
    } catch {
      pending.push(file.record.path);
    }
  }
  return { completed, pending };
}

function writeFilesForward(ctx: OwnershipOperationContext, transition: OwnershipTransition, files: PreparedFile[]): void {
  try {
    for (const file of files) {
      if (file.record.write === undefined) {
        continue;
      }
      validateRefs(ctx, transition);
      const current = currentBytes(ctx, file.record.path, file.target);
      const currentDigest = bytesDigest(current);
      if (currentDigest === file.record.write.after) {
        continue;
      }
      if (currentDigest !== file.record.write.before) {
        throw changedSideError(transition, file, current);
      }
      writePreparedFile(ctx, transition, file);
    }
  } catch (error) {
    const sides = classifyWritePaths(ctx, files);
    throw recoveryError(transition, `Ownership operation ${transition.operationId} stopped during a prepared worktree write.`, {
      completedPaths: sides.completed,
      pendingPaths: sides.pending,
      cause: error instanceof Error ? error.message : String(error),
    });
  }
}

function updateRefsForward(
  ctx: OwnershipOperationContext,
  transition: OwnershipTransition,
): void {
  for (const ref of transition.refs) {
    const current = recordedRefValue(ctx, ref);
    if (current === ref.after) {
      continue;
    }
    if (current !== ref.before) {
      throw recoveryError(transition, `Ref ${ref.name} changed before its prepared update.`, {
        ref: ref.name, before: ref.before, after: ref.after, current,
      });
    }
    if (ref.kind === "detached-head") {
      if (ref.after === null) {
        throw recoveryError(transition, "A detached HEAD deletion is not a supported prepared effect.", {
          ref: ref.name,
        });
      }
      const result = pal.refs.updateRefNoDeref("HEAD", ref.after, ctx.repoRoot, ref.before ?? undefined);
      if (result.status !== 0) {
        throw new Error(`detached HEAD CAS failed: ${result.stderr.trim()}`);
      }
    } else if (ref.after === null) {
      if (ref.before !== null) {
        const result = pal.refs.deleteRef(ref.name, ctx.repoRoot, ref.before);
        if (result.status !== 0) {
          throw new Error(`ref deletion CAS failed for ${ref.name}: ${result.stderr.trim()}`);
        }
      }
    } else {
      pal.refs.updateRefCas(ref.name, ref.after, ref.before, ctx.repoRoot);
    }
    const after = recordedRefValue(ctx, ref);
    if (after !== ref.after) {
      throw new Error(`ref ${ref.name} did not reopen at its recorded after value`);
    }
  }
}

function commitResult(transition: OwnershipTransition): string | null {
  if (transition.command !== "submit") {
    return null;
  }
  const headRef = transition.head.ref;
  const headUpdate = transition.refs.find((ref) => ref.kind === "detached-head" && headRef === null ||
    ref.kind === "ref" && ref.name === headRef);
  const submittedRef = headUpdate ?? transition.refs.find((ref) => ref.after !== null);
  return submittedRef?.after ?? null;
}

export async function resumeOwnershipOperation(
  ctx: OwnershipOperationContext,
  request: OwnershipOperationIdentity,
  refreshIndex?: OwnershipIndexRefresh,
): Promise<{ status: "completed"; operationId: string; commit: string | null }> {
  const snapshot = readPendingSnapshot(ctx);
  const transition = snapshot.pending.transition;
  if (transition === undefined) {
    throw recoveryError(request, "No staged ownership operation is available to resume.");
  }
  if (request.operationId !== transition.operationId || request.command !== transition.command ||
    !isDeepStrictEqual(request.args, transition.args)) {
    throw recoveryError(transition, "Recovery request does not match the recorded operation command and arguments.", {
      requested: {
        operationId: request.operationId,
        command: request.command,
        args: request.args,
      },
    });
  }
  const parsed = parseOwnershipTransition(transition, `${snapshot.file}:transition`);
  if (ownershipPendingRevision(snapshot.pending) !== parsed.stagedPending) {
    throw recoveryError(parsed, "Pending metadata drifted after ownership operation staging.", {
      expectedStagedPending: parsed.stagedPending,
      currentStagedPending: ownershipPendingRevision(snapshot.pending),
    });
  }
  return runPreparedOwnershipOperation(ctx, snapshot.pending, parsed, () => finalizeMetadata(ctx, parsed), refreshIndex);
}

/** The caller retains the sole durable authority and finalizes its own metadata. */
export async function runPreparedOwnershipOperation(
  ctx: OwnershipOperationContext,
  pending: PendingStateV3,
  transition: OwnershipTransition,
  finalize: () => Promise<void>,
  refreshIndex?: OwnershipIndexRefresh,
  beforeWork?: () => void | Promise<void>,
): Promise<{ status: "completed"; operationId: string; commit: string | null }> {
  const parsed = parseOwnershipTransition(transition);
  if (ownershipPendingRevision(pending) !== parsed.stagedPending) {
    throw recoveryError(parsed, "The recorded ownership source metadata changed.");
  }
  validateAfterChangelists(pending, parsed);
  validateCheckpoints(pending, parsed);
  const needsIndexRefresh = parsed.files.some((file) => file.index !== undefined);
  if (needsIndexRefresh && refreshIndex === undefined) {
    throw recoveryError(parsed, "Ownership operation includes selected index entries but no verified index refresher was supplied.", {
      indexRefreshRequired: true,
    });
  }
  const currentRefs = validateRefs(ctx, parsed);
  const submitted = isSubmittedCommit(parsed, currentRefs);
  const preparedFiles = await validateTargetState(ctx, pending, parsed, submitted);
  await beforeWork?.();

  if (!submitted) {
    writeFilesForward(ctx, parsed, preparedFiles);
  }
  try {
    updateRefsForward(ctx, parsed);
  } catch (error) {
    const sides = classifyWritePaths(ctx, preparedFiles);
    throw recoveryError(parsed, `Ownership operation ${parsed.operationId} stopped during a prepared ref update.`, {
      completedPaths: sides.completed,
      pendingPaths: sides.pending,
      cause: error instanceof Error ? error.message : String(error),
    });
  }
  if (needsIndexRefresh) {
    try {
      await refreshIndex!(parsed);
    } catch (error) {
      const sides = classifyWritePaths(ctx, preparedFiles);
      throw recoveryError(parsed, `Ownership operation ${parsed.operationId} stopped during selected index refresh.`, {
        completedPaths: sides.completed,
        pendingPaths: sides.pending,
        cause: error instanceof Error ? error.message : String(error),
      });
    }
  }
  validateRefs(ctx, parsed);
  await finalize();
  return { status: "completed", operationId: parsed.operationId, commit: commitResult(parsed) };
}
