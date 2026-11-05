import { createHash, randomUUID } from "node:crypto";
import { isDeepStrictEqual } from "node:util";
import type { CarryConflict, PendingStateV3 } from "../domain/types.js";
import { depotToRepoRel } from "../domain/depotPath.js";
import { SodaError } from "../errors.js";
import { readHeadDirect } from "../git/head.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { mergeTips } from "../merge/mergeTips.js";
import { fs } from "../platform/hostFs.js";
import { awaitConflictBarrier } from "../workspace/conflictBarrier.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { deleteCarryJournal, parseCarryJournalV2, type CarryJournal } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { readPending, writeJsonAtomic } from "../workspace/pending.js";
import { carryJournalPath, pendingPath, worktreeDir } from "../workspace/paths.js";
import { checkpointChangelists, resolveCheckpointOwnership } from "./ownership.js";
import { readHeadWorktreeForm } from "./reconstruct.js";
import { ownershipOperationAfterPending, ownershipPendingRevision, readOwnershipWorkImage,
  runPreparedOwnershipOperation, type OwnershipOperationContext } from "./operation.js";
import { prepareOwnershipTransition, type OwnershipTransitionPreparation } from "./transition.js";

function stopped(message: string): never {
  throw new SodaError({
    code: "OWNERSHIP_RECOVERY_REQUIRED",
    sdMessage: message,
    hint: "Keep the carry journal, pending state, and current work intact. Inspect recovery before retrying pull.",
    detail: { code: "OWNERSHIP_RECOVERY_REQUIRED" },
  });
}

function bytes(value: string | null): Buffer | null {
  return value === null ? null : Buffer.from(value, "base64");
}

function hash(value: Buffer): string {
  return createHash("sha256").update(value).digest("hex");
}

function capturedPending(current: PendingStateV3, journal: CarryJournal): boolean {
  if (current.transition !== undefined) {
    return false;
  }
  const restored = structuredClone(current);
  const carried = new Set(journal.files.map((file) => file.repoRel));
  for (const [name, original] of Object.entries(journal.pending.changelists)) {
    const live = restored.changelists[name];
    if (live === undefined) {
      if (original.files.length === 0 || original.files.some((file) => !carried.has(depotToRepoRel(file.depotPath)))) {
        return false;
      }
      restored.changelists[name] = structuredClone(original);
      continue;
    }
    if (live.files.some((file) => !original.files.some((expected) => isDeepStrictEqual(expected, file)))) {
      return false;
    }
    live.files = original.files.filter((file) => carried.has(depotToRepoRel(file.depotPath)) ||
      live.files.some((existing) => isDeepStrictEqual(existing, file))).map((file) => structuredClone(file));
  }
  for (const [depotPath, checkpoint] of Object.entries(journal.pending.ownership ?? {})) {
    if (!carried.has(depotToRepoRel(depotPath))) {
      continue;
    }
    const live = restored.ownership?.[depotPath];
    if (live !== undefined && !isDeepStrictEqual(live, checkpoint)) {
      return false;
    }
    if (live === undefined && Object.values(current.changelists).some((cl) =>
      cl.files.some((file) => file.depotPath === depotPath))) {
      return false;
    }
    restored.ownership ??= {};
    restored.ownership[depotPath] = structuredClone(checkpoint);
  }
  return isDeepStrictEqual(restored, journal.pending);
}

function prepareCarry(ctx: OwnershipOperationContext, journal: CarryJournal) {
  const head = readHeadDirect(ctx.repoRoot);
  const files: OwnershipTransitionPreparation["files"] = [];
  const conflicts: CarryConflict[] = [];
  const createdAt = new Date().toISOString();
  for (const captured of journal.files) {
    const source = Object.entries(journal.pending.changelists).flatMap(([cl, changelist]) =>
      changelist.files.filter((file) => depotToRepoRel(file.depotPath) === captured.repoRel).map((file) => ({ cl, file })));
    const first = source.find((record) => record.file.auto !== true) ?? source[0];
    if (first === undefined || !isDeepStrictEqual([...new Set(source.map((record) => record.cl))].sort(), [...captured.cls].sort())) {
      stopped(`Captured opened identity disagrees with carry custody for ${captured.repoRel}.`);
    }
    const current = readOwnershipWorkImage(ctx, captured.repoRel);
    const base = readHeadWorktreeForm(ctx.repoRoot, captured.repoRel);
    const outcome = mergeTips(ctx.repoRoot, { base: bytes(captured.base), ours: bytes(captured.ours), theirs: base });
    const after = outcome.kind === "clean-delete" ? null : outcome.kind === "clean-write" ? outcome.bytes : outcome.markerBytes;
    const accepted = [bytes(captured.ours), bytes(captured.base), base, after];
    if (captured.live !== undefined) {
      accepted.push(bytes(captured.live));
    }
    if (!accepted.some((candidate) => isDeepStrictEqual(candidate, current))) {
      stopped(`Newer editor work prevents carry replay for ${captured.repoRel}.`);
    }
    const depotPath = first.file.depotPath;
    const beforeCheckpoint = journal.pending.ownership?.[depotPath] ?? null;
    let afterCheckpoint = beforeCheckpoint;
    let afterOwners = captured.cls;
    if (isDeepStrictEqual(after, base)) {
      afterCheckpoint = null;
      afterOwners = [];
    } else if (beforeCheckpoint !== null && base !== null && after !== null) {
      const blob = head.sha === null ? null : lookupBlobAt(head.sha, captured.repoRel, ctx.repoRoot);
      if (blob === null) {
        stopped(`The current carry base is unavailable for ${captured.repoRel}.`);
      }
      const resolution = resolveCheckpointOwnership({
        path: captured.repoRel, depotPath, pendingRevision: ownershipPendingRevision(journal.pending),
        basis: beforeCheckpoint, baseIdentity: { commit: head.sha, blob, digest: hash(base) }, base, work: after,
      });
      if (resolution.status === "resolved") {
        afterCheckpoint = resolution.nextCheckpoint;
      }
      afterOwners = [...checkpointChangelists(afterCheckpoint ?? beforeCheckpoint)];
    }
    if (outcome.kind === "conflict") {
      conflicts.push({
        path: captured.repoRel, cls: captured.cls, base: captured.base, ours: captured.ours,
        theirs: base?.toString("base64") ?? null, materialized: outcome.markerBytes.toString("base64"),
        viewFlushed: false, createdAt,
      });
    }
    files.push({
      path: captured.repoRel, depotPath, beforeCheckpoint, afterCheckpoint,
      beforeOwners: beforeCheckpoint === null ? captured.cls : [...checkpointChangelists(beforeCheckpoint)],
      afterOwners, workBefore: current, write: { before: current, after },
    });
  }
  return { files, conflicts, head: { sha: head.sha, ref: head.ref } };
}

export async function replayCarryJournal(ctx: OwnershipOperationContext, journal: CarryJournal): Promise<CarryConflict[]> {
  if (journal.pending.transition !== undefined) {
    stopped("An ownership transition and carry custody must be inspected before replay.");
  }
  if (journal.files.length === 0) {
    deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
    return [];
  }
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  const source = fs.readFileSync(pendingFile);
  const current = readPending(ctx.workspaceDir, ctx.wtName);
  if (journal.transition !== undefined) {
    const after = ownershipOperationAfterPending(ctx, journal.pending, journal.transition);
    if (!isDeepStrictEqual(after, journal.pending) && isDeepStrictEqual(current, after)) {
      deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
      return readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
    }
  }
  const prepared = prepareCarry(ctx, journal);
  const transition = journal.transition ?? prepareOwnershipTransition({
    operationId: randomUUID(), command: "pull", args: [], sourcePending: hash(source),
    stagedPending: ownershipPendingRevision(journal.pending), head: prepared.head, refs: [], files: prepared.files,
  });
  const after = ownershipOperationAfterPending(ctx, journal.pending, transition);
  if (!capturedPending(current, journal)) {
    stopped("Newer pending ownership prevents carry replay.");
  }
  const authority = parseCarryJournalV2({ ...journal, transition });
  if (journal.transition === undefined) {
    writeJsonAtomic(carryJournalPath(ctx.workspaceDir, ctx.wtName), authority);
  }
  await runPreparedOwnershipOperation(ctx, journal.pending, transition, async () => {
    await withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), async () => {
      if (!isDeepStrictEqual(readPending(ctx.workspaceDir, ctx.wtName), journal.pending)) {
        stopped("Pending state changed before carry ownership finalization.");
      }
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: 1, conflicts: prepared.conflicts.map((conflict) => ({ ...conflict, viewFlushed: true })),
      });
      writeJsonAtomic(pendingFile, after);
    });
  }, undefined, async () => {
    await withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), async () => {
      if (!fs.readFileSync(pendingFile).equals(source)) {
        stopped("Pending state changed before carry replay.");
      }
      if (!isDeepStrictEqual(current, journal.pending)) {
        writeJsonAtomic(pendingFile, journal.pending);
      }
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 1, conflicts: prepared.conflicts });
    });
    await awaitConflictBarrier(ctx.workspaceDir);
  });
  deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
  return prepared.conflicts;
}
