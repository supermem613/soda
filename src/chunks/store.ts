import { createHash } from "node:crypto";
import path from "node:path";
import { SodaError } from "../errors.js";
import { DEFAULT_CL, type PendingStateV3 } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { worktreeForm } from "../git/materialize.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { fs } from "../platform/hostFs.js";
import { assertNoOwnershipTransition, ensureChangelist, normalizePath, resetPendingOwnershipToV3, readPending, withOwnershipCheckpoint, writeJsonAtomic } from "../workspace/pending.js";
import { pendingPath, repoWorkspaceDir, worktreeDir } from "../workspace/paths.js";
import { withLock } from "../workspace/locks.js";
import { resolveCheckpointOwnership, type OwnershipInput } from "./ownership.js";
import { assertChunkableFile } from "./preflight.js";
import type { OwnershipAssignmentRequest } from "./mutate.js";
import { prepareOwnershipPublication, validateOwnershipPublicationSource, type PreparedOwnershipPublication } from "./publish.js";

type OwnershipStoreContext = Parameters<typeof prepareOwnershipPublication>[0];

export interface TextOwnershipSnapshot {
  pending: PendingStateV3;
  input: OwnershipInput;
}

export type CommittedOwnershipAssignment = Omit<PreparedOwnershipPublication, "status"> & { status: "committed" };

/** Callers hold repository admission, carry, and workspace guards before this pending lock. */
export async function assignTextOwnership(
  ctx: OwnershipStoreContext,
  depotPath: string,
  request: OwnershipAssignmentRequest,
): Promise<CommittedOwnershipAssignment> {
  return withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), async () => {
    const snapshot = readTextOwnershipSnapshot(ctx, depotPath);
    const prepared = await prepareOwnershipPublication(ctx, snapshot.input, request);
    const current = readTextOwnershipSnapshot(ctx, depotPath);
    validateOwnershipPublicationSource(prepared, resolveCheckpointOwnership(current.input));
    const after = withOwnershipCheckpoint(current.pending, depotPath, prepared.checkpoint);
    writeJsonAtomic(pendingPath(ctx.workspaceDir, ctx.wtName), after);
    return { ...prepared, status: "committed" };
  });
}

export function readOwnershipResolution(repoRoot: string, depotPath: string) {
  return resolveCheckpointOwnership(readTextOwnershipSnapshot({
    repoRoot, workspaceDir: repoWorkspaceDir(repoRoot), wtName: worktreeName(repoRoot),
  }, depotPath).input);
}

export function readTextOwnershipSnapshot(
  ctx: Pick<OwnershipStoreContext, "repoRoot" | "workspaceDir" | "wtName">,
  depotPath: string,
): TextOwnershipSnapshot {
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  const bytes = fs.existsSync(pendingFile) ? fs.readFileSync(pendingFile) : Buffer.alloc(0);
  const pending = bytes.length > 0 ? resetPendingOwnershipToV3(JSON.parse(bytes.toString("utf8")), pendingFile)
    : readPending(ctx.workspaceDir, ctx.wtName);
  assertNoOwnershipTransition(pending);
  const records = Object.entries(pending.changelists).flatMap(([cl, changelist]) =>
    changelist.files.filter((file) => file.depotPath === depotPath).map((file) => ({ cl, file })));
  let first = records.find((record) => record.file.auto !== true) ?? records[0];
  const workspacePath = first?.file.workspacePath ?? depotToWorkspace(depotPath, ctx.repoRoot);
  for (const record of records) {
    const other = record.file;
    if (first !== undefined && (normalizePath(other.workspacePath) !== normalizePath(workspacePath) ||
      other.action !== first.file.action || other.type !== first.file.type || other.haveRev !== first.file.haveRev)) {
      throw new SodaError({ code: "PENDING_STATE_INVALID", sdMessage: `Conflicting opened records for ${depotPath}.` });
    }
  }
  const relative = path.relative(ctx.repoRoot, workspacePath);
  if (relative === "" || relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) {
    throw new SodaError({ code: "PENDING_STATE_INVALID", sdMessage: `Opened path is outside the worktree for ${depotPath}.` });
  }
  const repoRel = relative.split(path.sep).join("/");
  const head = readHeadDirect(ctx.repoRoot);
  const blob = head.sha === null ? null : lookupBlobAt(head.sha, repoRel, ctx.repoRoot);
  const base = blob === null ? null : worktreeForm(ctx.repoRoot, repoRel, { blobSha: blob });
  if (first === undefined) {
    const file = { workspacePath, depotPath, action: blob === null ? "add" as const : "edit" as const,
      type: "text", haveRev: blob ?? "0", openedAt: new Date().toISOString(), auto: true };
    first = { cl: DEFAULT_CL, file };
    ensureChangelist(pending, DEFAULT_CL);
    pending.changelists[DEFAULT_CL].files.push(file);
    records.push(first);
  }
  const file = first.file;
  assertChunkableFile(file.workspacePath, file, base);
  if (base === null || blob === null || head.sha === null) {
    throw new SodaError({
      code: "OWNERSHIP_UNRESOLVED", sdMessage: `Current base is unavailable for ${repoRel}.`,
      hint: "Inspect the current full-file diff before assigning ownership.",
    });
  }
  let basis: OwnershipInput["basis"] | undefined = pending.ownership?.[depotPath];
  if (basis === undefined) {
    const owners = new Set(records.map((record) => record.cl));
    if (owners.size !== 1) {
      throw new SodaError({ code: "PENDING_STATE_INVALID", sdMessage: `Shared file ${repoRel} has no ownership checkpoint.` });
    }
    basis = { kind: "whole-file", cl: first.cl };
  }
  return { pending, input: {
    path: repoRel, depotPath, pendingRevision: createHash("sha256").update(bytes).digest("hex"), basis,
    baseIdentity: { commit: head.sha, blob, digest: createHash("sha256").update(base).digest("hex") },
    base, work: fs.readFileSync(file.workspacePath),
  } };
}
