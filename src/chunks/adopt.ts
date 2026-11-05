import { createHash, randomUUID } from "node:crypto";
import path from "node:path";
import { SodaError } from "../errors.js";
import { readHeadDirect } from "../git/head.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { fs } from "../platform/hostFs.js";
import type { JsonObject } from "../domain/json.js";
import { readHeadWorktreeForm } from "./reconstruct.js";
import { z } from "zod";
import {
  createOwnershipCheckpoint,
  parseOwnershipCheckpoint,
  parseOwnershipTransition,
  type OwnershipCheckpoint,
  type OwnershipTransition,
  type OwnershipTransitionFile,
} from "./checkpoint.js";
import { ownershipPendingRevision, type OwnershipOperationContext } from "./operation.js";
import { ownershipStateEvidenceEntries } from "./evidence.js";
import { parsePendingV3, adoptPendingOwnership, type OwnershipAdoptionReplacement } from "../workspace/pending.js";
import { withCarryGuard } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { carryJournalPath, conflictsPath, pendingPath } from "../workspace/paths.js";
import { writeVerifiedStateSubset } from "../pack/stateSubset.js";
import { readArchive } from "../pack/zip.js";

type LstatStats = Exclude<ReturnType<typeof fs.lstatSync>, undefined>;

interface FileIdentity {
  dev: number | bigint;
  ino: number | bigint;
  mode: number | bigint;
  size: number | bigint;
  mtimeMs: number | bigint;
  ctimeMs: number | bigint;
}

interface WorkImage {
  bytes: Buffer | null;
  identity: FileIdentity | null;
}

interface BaseImage {
  blob: string | null;
  bytes: Buffer | null;
}

interface AdoptedTarget {
  record: OwnershipTransitionFile;
  work: WorkImage;
  base: BaseImage;
  checkpoint: OwnershipCheckpoint;
  workspacePath: string;
}

interface WorkspaceRecord {
  archiveName: string;
  sourcePath: string;
  bytes: Buffer | null;
}

interface WorktreeTargetInspection {
  target: string;
  stat: LstatStats | null;
}

interface OwnershipAdoptionErrorDetail extends JsonObject {
  path?: string;
  blob?: string;
  recordedOperationId?: string;
  expectedHead?: { sha: string | null; ref: string | null };
  currentHead?: { sha: string | null; ref: string | null };
}

interface AdoptionSnapshot {
  rawPending: Buffer;
  transition: OwnershipTransition;
  head: { sha: string | null; ref: string | null };
  targets: AdoptedTarget[];
  workspaceRecords: WorkspaceRecord[];
  pendingDrifted: boolean;
}

const fileSystemErrorSchema = z.object({ code: z.string() }).passthrough();

function isErrnoCode(error: Error, code: string): boolean {
  const parsed = fileSystemErrorSchema.safeParse(error);
  return parsed.success && parsed.data.code === code;
}

export interface OwnershipAdoptionResult {
  status: "adopted";
  operationId: string;
  archive: string;
  pendingDrifted: boolean;
  files: string[];
  wholeFileAssignmentCommands: string[];
  componentAssignmentGuidance: string;
}

function hash(bytes: Buffer | string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function lstatOrNull(target: string): LstatStats | null {
  try {
    return fs.lstatSync(target);
  } catch (error) {
    if (error instanceof Error && isErrnoCode(error, "ENOENT")) {
      return null;
    }
    throw error;
  }
}

function fileIdentity(stat: LstatStats): FileIdentity {
  return {
    dev: stat.dev,
    ino: stat.ino,
    mode: stat.mode,
    size: stat.size,
    mtimeMs: stat.mtimeMs,
    ctimeMs: stat.ctimeMs,
  };
}

function sameIdentity(left: FileIdentity | null, right: FileIdentity | null): boolean {
  return left === null
    ? right === null
    : right !== null && left.dev === right.dev && left.ino === right.ino &&
      left.mode === right.mode && left.size === right.size &&
      left.mtimeMs === right.mtimeMs && left.ctimeMs === right.ctimeMs;
}

function changed(operationId: string, message: string, detail: OwnershipAdoptionErrorDetail = {}): never {
  throw new SodaError({
    code: "OWNERSHIP_CHANGED",
    sdMessage: message,
    hint: "Keep pending state, current worktree bytes, and the ownership transition intact; inspect recovery before retrying.",
    detail: { code: "OWNERSHIP_CHANGED", operationId, ...detail },
  });
}

function recoveryRequired(operationId: string, message: string, detail: OwnershipAdoptionErrorDetail = {}): never {
  throw new SodaError({
    code: "OWNERSHIP_RECOVERY_REQUIRED",
    sdMessage: message,
    hint: "Keep pending state and all worktree files intact, then inspect sd recovery scan.",
    detail: { code: "OWNERSHIP_RECOVERY_REQUIRED", operationId, ...detail },
  });
}

function pathWithin(root: string, target: string): boolean {
  const relative = path.relative(root, target);
  return relative !== "" && relative !== ".." &&
    !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
}

function inspectWorktreeTarget(ctx: OwnershipOperationContext, relative: string): WorktreeTargetInspection {
  const root = path.resolve(ctx.repoRoot);
  const target = path.resolve(root, ...relative.split(/[\\/]/));
  if (!pathWithin(root, target)) {
    recoveryRequired("", `Ownership target ${relative} is outside the worktree.`, { path: relative });
  }
  const rootStat = lstatOrNull(root);
  if (rootStat === null || rootStat.isSymbolicLink() || !rootStat.isDirectory()) {
    recoveryRequired("", "The ownership worktree root is missing, linked, or not a directory.", { path: relative });
  }
  const components = path.relative(root, target).split(path.sep);
  let current = root;
  for (let index = 0; index < components.length; index += 1) {
    current = path.join(current, components[index]!);
    const stat = lstatOrNull(current);
    const isTarget = index === components.length - 1;
    if (stat === null) {
      return { target, stat: null };
    }
    if (stat.isSymbolicLink()) {
      recoveryRequired("", `Ownership target ${relative} traverses a symbolic link or junction.`, { path: relative });
    }
    if (isTarget) {
      if (!stat.isFile()) {
        recoveryRequired("", `Ownership target ${relative} is not a regular file.`, { path: relative });
      }
      return { target, stat };
    }
    if (!stat.isDirectory()) {
      recoveryRequired("", `Ownership target ${relative} has a non-directory ancestor.`, { path: relative });
    }
  }
  recoveryRequired("", `Ownership target ${relative} is invalid.`, { path: relative });
}

function readWorkImage(ctx: OwnershipOperationContext, operationId: string, relative: string): WorkImage {
  const first = inspectWorktreeTarget(ctx, relative);
  if (first.stat === null) {
    return { bytes: null, identity: null };
  }
  const identity = fileIdentity(first.stat);
  const bytes = fs.readFileSync(first.target);
  const reopened = inspectWorktreeTarget(ctx, relative);
  const afterIdentity = reopened.stat === null ? null : fileIdentity(reopened.stat);
  if (reopened.target !== first.target || !sameIdentity(identity, afterIdentity)) {
    changed(operationId, `Ownership target ${relative} changed type or identity while being read.`, { path: relative });
  }
  return { bytes, identity };
}

function readWorkspaceRecord(operationId: string, archiveName: string, sourcePath: string): WorkspaceRecord {
  const first = lstatOrNull(sourcePath);
  if (first === null) {
    return { archiveName, sourcePath, bytes: null };
  }
  if (first.isSymbolicLink() || !first.isFile()) {
    recoveryRequired(operationId, `Recovery record ${archiveName} is not a regular file.`, { path: sourcePath });
  }
  const identity = fileIdentity(first);
  const bytes = fs.readFileSync(sourcePath);
  const reopened = lstatOrNull(sourcePath);
  const afterIdentity = reopened === null ? null : fileIdentity(reopened);
  if (!sameIdentity(identity, afterIdentity)) {
    changed(operationId, `Recovery record ${archiveName} changed while being read.`, { path: sourcePath });
  }
  return { archiveName, sourcePath, bytes };
}

function readBaseImage(ctx: OwnershipOperationContext, head: AdoptionSnapshot["head"], relative: string): BaseImage {
  if (head.sha === null) {
    return { blob: null, bytes: null };
  }
  const depotRelative = relative.split("\\").join("/");
  const blob = lookupBlobAt(head.sha, depotRelative, ctx.repoRoot);
  if (blob === null) {
    return { blob: null, bytes: null };
  }
  const bytes = readHeadWorktreeForm(ctx.repoRoot, depotRelative);
  if (bytes === null) {
    recoveryRequired("", `HEAD blob for ${relative} could not be reopened in worktree form.`, { path: relative, blob });
  }
  return { blob, bytes };
}

function decodeTransitionCheckpoint(
  transitionFile: OwnershipTransitionFile,
  frame: OwnershipTransitionFile["beforeCheckpoint"],
): OwnershipCheckpoint | null {
  if (frame === null) {
    return null;
  }
  const decode = (digest: string | null): string | null => {
    if (digest === null) {
      return null;
    }
    const image = transitionFile.images[digest];
    if (image === undefined) {
      recoveryRequired("", `Transition ${transitionFile.path} is missing checkpoint image ${digest}.`, {
        path: transitionFile.path,
      });
    }
    return image;
  };
  return parseOwnershipCheckpoint({
    ...frame,
    base: decode(frame.base),
    work: decode(frame.work),
  }, `ownership adoption:${transitionFile.path}`);
}

function checkpointOwners(checkpoint: OwnershipCheckpoint | null): string[] {
  if (checkpoint === null) {
    return [];
  }
  return checkpoint.kind === "unresolved-file"
    ? checkpoint.claims.map((claim) => claim.cl)
    : checkpoint.regions.flatMap((region) => region.kind === "edit" ? [region.cl] :
      region.kind === "unresolved" ? region.claims.map((claim) => claim.cl) : []);
}

function currentOwners(pending: ReturnType<typeof parsePendingV3>, depotPath: string): string[] {
  return Object.entries(pending.changelists).flatMap(([cl, changelist]) =>
    changelist.files.some((file) => file.depotPath === depotPath) ? [cl] : []);
}

function createAdoptionCheckpoint(
  operationId: string,
  transitionFile: OwnershipTransitionFile,
  pending: ReturnType<typeof parsePendingV3>,
  head: AdoptionSnapshot["head"],
  base: BaseImage,
  work: WorkImage,
): OwnershipCheckpoint {
  const before = decodeTransitionCheckpoint(transitionFile, transitionFile.beforeCheckpoint);
  const after = decodeTransitionCheckpoint(transitionFile, transitionFile.afterCheckpoint);
  const candidates = new Set([
    ...transitionFile.beforeOwners,
    ...transitionFile.afterOwners,
    ...checkpointOwners(pending.ownership?.[transitionFile.depotPath] ?? null),
    ...checkpointOwners(before),
    ...checkpointOwners(after),
    ...currentOwners(pending, transitionFile.depotPath),
  ]);
  if (candidates.size === 0) {
    recoveryRequired(operationId, `Ownership target ${transitionFile.path} has no recorded candidate changelist.`, {
      path: transitionFile.path,
    });
  }
  const claims = [...candidates].map((cl) => ({
    id: `adopt-${hash(`${operationId}\0${transitionFile.depotPath}\0${cl}`).slice(0, 40)}`,
    cl,
  }));
  const baseIdentity = base.bytes === null || base.blob === null
    ? null
    : {
      commit: head.sha,
      blob: base.blob,
      digest: hash(base.bytes),
    };
  return createOwnershipCheckpoint({
    kind: "unresolved-file",
    baseIdentity,
    base: base.bytes?.toString("base64") ?? null,
    work: work.bytes?.toString("base64") ?? null,
    claims,
  });
}

function originalEvidenceCheckpoints(
  pending: ReturnType<typeof parsePendingV3>,
  transition: OwnershipTransition,
): Map<string, OwnershipCheckpoint> {
  const checkpoints = new Map<string, OwnershipCheckpoint>();
  for (const [depotPath, checkpoint] of Object.entries(pending.ownership ?? {})) {
    checkpoints.set(`pending:${depotPath}`, parseOwnershipCheckpoint(checkpoint));
  }
  for (const file of transition.files) {
    const before = decodeTransitionCheckpoint(file, file.beforeCheckpoint);
    const after = decodeTransitionCheckpoint(file, file.afterCheckpoint);
    if (before !== null) {
      checkpoints.set(`${file.depotPath}#before`, before);
    }
    if (after !== null) {
      checkpoints.set(`${file.depotPath}#after`, after);
    }
  }
  return checkpoints;
}

function captureWorkspaceRecords(ctx: OwnershipOperationContext, operationId: string): WorkspaceRecord[] {
  return [
    readWorkspaceRecord(operationId, `workspace/worktrees/${ctx.wtName}/carry-journal.json`,
      carryJournalPath(ctx.workspaceDir, ctx.wtName)),
    readWorkspaceRecord(operationId, `workspace/worktrees/${ctx.wtName}/conflicts.json`,
      conflictsPath(ctx.workspaceDir, ctx.wtName)),
  ];
}

function observe(
  ctx: OwnershipOperationContext,
  operationId: string,
): AdoptionSnapshot {
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  let rawPending: Buffer;
  try {
    rawPending = fs.readFileSync(pendingFile);
  } catch (error) {
    if (error instanceof Error && isErrnoCode(error, "ENOENT")) {
      recoveryRequired(operationId, "No pending ownership operation is available to adopt.");
    }
    throw error;
  }
  const pending = parsePendingV3(JSON.parse(rawPending.toString("utf8")), pendingFile);
  if (!pending.transition) {
    recoveryRequired(operationId, "No staged ownership operation is available to adopt.");
  }
  const transition = parseOwnershipTransition(pending.transition, `${pendingFile}:transition`);
  if (operationId.length === 0 || transition.operationId !== operationId) {
    recoveryRequired(operationId, "Recovery request does not match the recorded ownership operation.", {
      recordedOperationId: transition.operationId,
    });
  }
  const directHead = readHeadDirect(ctx.repoRoot);
  const head = { sha: directHead.sha, ref: directHead.ref };
  const targets = transition.files.map((record): AdoptedTarget => {
    const work = readWorkImage(ctx, operationId, record.path);
    const base = readBaseImage(ctx, head, record.path);
    const checkpoint = createAdoptionCheckpoint(operationId, record, pending, head, base, work);
    const workspacePath = path.resolve(ctx.repoRoot, ...record.path.split(/[\\/]/));
    return { record, work, base, checkpoint, workspacePath };
  });
  const afterHead = readHeadDirect(ctx.repoRoot);
  if (afterHead.sha !== head.sha || afterHead.ref !== head.ref) {
    changed(operationId, "HEAD changed while recovery adoption was observing current work.", {
      expectedHead: head,
      currentHead: { sha: afterHead.sha, ref: afterHead.ref },
    });
  }
  return {
    rawPending,
    transition,
    head,
    targets,
    workspaceRecords: captureWorkspaceRecords(ctx, operationId),
    pendingDrifted: ownershipPendingRevision(pending) !== transition.stagedPending,
  };
}

function verifyObservedSnapshot(ctx: OwnershipOperationContext, observed: AdoptionSnapshot): void {
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  let raw: Buffer;
  try {
    raw = fs.readFileSync(pendingFile);
  } catch (error) {
    if (error instanceof Error && isErrnoCode(error, "ENOENT")) {
      changed(observed.transition.operationId, "Pending state disappeared during ownership recovery adoption.");
    }
    throw error;
  }
  if (!raw.equals(observed.rawPending)) {
    changed(observed.transition.operationId, "Pending state changed during ownership recovery archive export.");
  }
  const head = readHeadDirect(ctx.repoRoot);
  if (head.sha !== observed.head.sha || head.ref !== observed.head.ref) {
    changed(observed.transition.operationId, "HEAD changed during ownership recovery archive export.", {
      expectedHead: observed.head,
      currentHead: { sha: head.sha, ref: head.ref },
    });
  }
  for (const target of observed.targets) {
    const work = readWorkImage(ctx, observed.transition.operationId, target.record.path);
    if (!sameIdentity(target.work.identity, work.identity) ||
      (target.work.bytes === null ? work.bytes !== null :
        work.bytes === null || !target.work.bytes.equals(work.bytes))) {
      changed(observed.transition.operationId, `Current work image changed during recovery archive export for ${target.record.path}.`, {
        path: target.record.path,
      });
    }
    const base = readBaseImage(ctx, observed.head, target.record.path);
    if (base.blob !== target.base.blob ||
      (target.base.bytes === null ? base.bytes !== null :
        base.bytes === null || !target.base.bytes.equals(base.bytes))) {
      changed(observed.transition.operationId, `Current HEAD base changed during recovery archive export for ${target.record.path}.`, {
        path: target.record.path,
      });
    }
  }
  for (const record of observed.workspaceRecords) {
    const current = readWorkspaceRecord(observed.transition.operationId, record.archiveName, record.sourcePath);
    if (record.bytes === null ? current.bytes !== null :
      current.bytes === null || !record.bytes.equals(current.bytes)) {
      changed(observed.transition.operationId, `Recovery record changed during archive export: ${record.archiveName}.`, {
        path: record.sourcePath,
      });
    }
  }
}

function ensureArchiveDirectory(workspaceDir: string, operationId: string): void {
  const workspaceStat = lstatOrNull(workspaceDir);
  if (workspaceStat === null || workspaceStat.isSymbolicLink() || !workspaceStat.isDirectory()) {
    recoveryRequired(operationId, "The soda workspace is missing, linked, or not a directory.");
  }
  const journal = path.join(workspaceDir, "journal");
  const journalStat = lstatOrNull(journal);
  if (journalStat === null) {
    fs.mkdirSync(journal);
  } else if (journalStat.isSymbolicLink() || !journalStat.isDirectory()) {
    recoveryRequired(operationId, "The workspace journal directory is not a regular directory.", { path: journal });
  }
}

async function writeAdoptionArchive(
  ctx: OwnershipOperationContext,
  operationId: string,
  entries: ReadonlyMap<string, Buffer>,
): Promise<string> {
  ensureArchiveDirectory(ctx.workspaceDir, operationId);
  const temporaryRelative = `journal/ownership-adopt-${randomUUID()}.tmp.dpk`;
  const temporary = path.join(ctx.workspaceDir, temporaryRelative);
  const destinationRelativeFromHash = (digest: string) => `journal/ownership-${digest}.dpk`;
  const archiveContext = { repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, wtName: ctx.wtName };
  fs.writeFileSync(temporary, Buffer.alloc(0), { flag: "wx" });
  try {
    await writeVerifiedStateSubset(archiveContext, temporary, entries, "preserve-ownership-recovery-adoption");
    const bytes = fs.readFileSync(temporary);
    const relative = destinationRelativeFromHash(hash(bytes));
    const destination = path.join(ctx.workspaceDir, relative);
    const existing = lstatOrNull(destination);
    if (existing !== null) {
      if (existing.isSymbolicLink() || !existing.isFile() || !fs.readFileSync(destination).equals(bytes)) {
        throw new SodaError({
          code: "OWNERSHIP_EVIDENCE_INVALID",
          sdMessage: `soda: verified ownership recovery archive differs at ${destination}.`,
          detail: { code: "OWNERSHIP_EVIDENCE_INVALID", archive: relative },
        });
      }
      fs.unlinkSync(temporary);
    } else {
      fs.renameSync(temporary, destination);
    }
    const reopenedBytes = fs.readFileSync(destination);
    if (!reopenedBytes.equals(bytes)) {
      throw new SodaError({
        code: "STATE_ARCHIVE_INVALID",
        sdMessage: `soda: state archive verification failed for ${destination}.`,
        hint: "Keep the original pending state and retry only after inspecting the archive.",
        detail: { code: "STATE_ARCHIVE_INVALID", archive: destination },
      });
    }
    const reopened = await readArchive(destination);
    if (reopened.size !== entries.size + 1 ||
      [...entries].some(([name, value]) => !reopened.get(name)?.equals(value))) {
      throw new SodaError({
        code: "STATE_ARCHIVE_INVALID",
        sdMessage: `soda: state archive verification failed for ${destination}.`,
        hint: "Keep the original pending state and retry only after inspecting the archive.",
        detail: { code: "STATE_ARCHIVE_INVALID", archive: destination },
      });
    }
    return relative;
  } finally {
    if (fs.existsSync(temporary)) {
      fs.unlinkSync(temporary);
    }
  }
}

function archiveEntries(
  ctx: OwnershipOperationContext,
  observed: AdoptionSnapshot,
  pending: ReturnType<typeof parsePendingV3>,
): Promise<Map<string, Buffer>> {
  return ownershipStateEvidenceEntries(ctx.workspaceDir, [observed.rawPending]).then((evidence) => {
    const entries = new Map(evidence);
    entries.set(`workspace/worktrees/${ctx.wtName}/pending.json`, Buffer.from(observed.rawPending));
    for (const record of observed.workspaceRecords) {
      if (record.bytes !== null) {
        entries.set(record.archiveName, Buffer.from(record.bytes));
      }
    }
    for (const target of observed.targets) {
      if (target.work.bytes !== null) {
        entries.set(`worktree/${target.record.path.split("\\").join("/")}`, Buffer.from(target.work.bytes));
      }
    }
    const checkpoints = Object.fromEntries(originalEvidenceCheckpoints(pending, observed.transition));
    entries.set("ownership.json", Buffer.from(JSON.stringify({ checkpoints }) + "\n", "utf8"));
    return entries;
  });
}

function attachArchive(checkpoint: OwnershipCheckpoint, archive: string): OwnershipCheckpoint {
  if (checkpoint.kind === "text") {
    return createOwnershipCheckpoint({
      kind: checkpoint.kind,
      baseIdentity: checkpoint.baseIdentity,
      base: checkpoint.base,
      work: checkpoint.work,
      regions: checkpoint.regions,
      archive,
    });
  }
  return createOwnershipCheckpoint({
    kind: checkpoint.kind,
    baseIdentity: checkpoint.baseIdentity,
    base: checkpoint.base,
    work: checkpoint.work,
    claims: checkpoint.claims,
    archive,
  });
}

function shellToken(value: string): string {
  return /^[A-Za-z0-9._/-]+$/.test(value) ? value : JSON.stringify(value);
}

function assignmentCommands(transition: OwnershipTransition): string[] {
  const commands = new Set<string>();
  for (const file of transition.files) {
    const checkpoint = decodeTransitionCheckpoint(file, file.afterCheckpoint) ??
      decodeTransitionCheckpoint(file, file.beforeCheckpoint);
    const owners = new Set([
      ...file.beforeOwners,
      ...file.afterOwners,
      ...checkpointOwners(checkpoint),
    ]);
    for (const cl of owners) {
      commands.add(`sd assign -c ${shellToken(cl)} ${shellToken(file.path)}`);
    }
  }
  return [...commands];
}

export async function adoptOwnershipOperation(
  ctx: OwnershipOperationContext,
  operationId: string,
): Promise<OwnershipAdoptionResult> {
  if (operationId.length === 0) {
    recoveryRequired(operationId, "Recovery adoption requires an operation ID.");
  }
  return withCarryGuard(ctx.workspaceDir, ctx.wtName, async () =>
    withLock(ctx.workspaceDir, async () => {
      const observed = observe(ctx, operationId);
      const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
      const pending = parsePendingV3(JSON.parse(observed.rawPending.toString("utf8")), pendingFile);
      const entries = await archiveEntries(ctx, observed, pending);
      const archive = await writeAdoptionArchive(ctx, operationId, entries);
      verifyObservedSnapshot(ctx, observed);

      const replacements = new Map<string, OwnershipAdoptionReplacement>();
      for (const target of observed.targets) {
        replacements.set(target.record.depotPath, {
          checkpoint: attachArchive(target.checkpoint, archive),
          workspacePath: target.workspacePath,
          action: target.base.blob === null ? "add" : target.work.bytes === null ? "delete" : "edit",
          haveRev: target.base.blob ?? "0",
          openedFile: target.record.afterFile,
        });
      }
      await adoptPendingOwnership(
        ctx.workspaceDir,
        ctx.wtName,
        observed.rawPending,
        operationId,
        replacements,
        () => verifyObservedSnapshot(ctx, observed),
      );
      return {
        status: "adopted",
        operationId,
        archive: path.join(ctx.workspaceDir, archive),
        pendingDrifted: observed.pendingDrifted,
        files: observed.targets.map((target) => target.record.path),
        wholeFileAssignmentCommands: assignmentCommands(observed.transition),
        componentAssignmentGuidance: "For text files, use sd chunk -c <cl> <path>:<start>-<end> after resolving file-wide recovery ownership; binary targets require whole-file assignment.",
      };
    }),
  );
}
