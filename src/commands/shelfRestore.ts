import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { createHash } from "node:crypto";
import { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdContext } from "../context.js";
import { depotToRepoRel, runCommand, runReadCommand } from "../runtime.js";
import { ensureChangelist, mutatePending, readPending } from "../workspace/pending.js";
import { readShelf, deleteShelf, shelfPath, type ShelfFile } from "../workspace/shelves.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { worktreeForm } from "../git/materialize.js";
import { hashBlob } from "../git/objects.js";
import { mergeTips, type MergeOutcome } from "../merge/mergeTips.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { removeManifestEntry } from "../workspace/shelfManifest.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import type { CarryConflict, PendingChangelist, PendingChangelistBlock, SdGlobalOpts } from "../domain/types.js";
import { listShelfEntries } from "../workspace/shelves-list.js";
import { resolveShelfOperand } from "../workspace/resolveOperand.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { pendingPath } from "../workspace/paths.js";
import { readTextOwnershipSnapshot } from "../chunks/store.js";
import { checkpointChangelists, resolveCheckpointOwnership } from "../chunks/ownership.js";
import { transportBaseOwnership } from "../chunks/lineage.js";
import { composeOwnershipCheckpoints } from "../chunks/mutate.js";
import type { OwnershipTransition, TextOwnershipCheckpoint } from "../chunks/checkpoint.js";
import { ownershipPendingRevision, readOwnershipOperation, readOwnershipWorkImage, resumeOwnershipOperation, stageOwnershipOperation } from "../chunks/operation.js";
import type { OwnershipTransitionPreparation } from "../chunks/transition.js";

/**
 * sd shelf restore [id] [-c <target-cl>] [-k] [-n] [-d <text>] [-f] — restore a shelf by id.
 * When id is omitted and exactly one shelf exists, that shelf is used.
 *
 * Reads <repo>/.sd/shelves/<id>.dpk and 3-way merges each shelved file onto the
 * current HEAD (base=orig at save, ours=shelved WIP, theirs=current HEAD), then
 * opens the results into the target pending CL. Restore is a one-way transform
 * by default: once the content is safely reopened in the target CL, the shelf is
 * consumed (popped). Pass -k to apply without consuming it.
 *
 * -n previews the merge plan without writing. -d <text> requires -n and adds
 * per-path reasons. -f takes the shelved WIP whole-file (or shelved delete)
 * instead of merging — the escape hatch when a 3-way result is not wanted.
 *
 * Shared text files compose transported shelf regions with resolved live owners.
 * Shared spans and insertion/deletion anchors refuse, including with -f.
 * The ownership transition retains the shelf identity through interrupted writes.
 *
 * The pop runs only after restoration is verified. Refusals during planning
 * leave work untouched. Interrupted shared effects retain custody for retry.
 */
export function registerShelfRestore(globals: SdGlobalOpts) {
  return async (
    id: string | undefined,
    cmdOpts: { c?: string; keep?: boolean; f?: boolean; dryRun?: boolean; explain?: string },
  ) => {
    const dryRun = cmdOpts.dryRun === true;
    const force = cmdOpts.f === true;
    const keep = cmdOpts.keep === true;
    const body = async (ctx: SdContext) => {
      if (cmdOpts.explain !== undefined && !dryRun) {
        throw new SodaError({ sdMessage: "soda: -d <text> requires -n." });
      }
      const resolved = resolveShelfOperand(id, listShelfEntries(ctx.workspaceDir), {
        commandHint: "sd shelf restore",
      });
      const src = resolved.id;
      const dst = cmdOpts.c ?? DEFAULT_CL;
      if (!isValidPendingClName(dst)) {
        throw invalidPendingClName(dst);
      }
      const archiveFile = shelfPath(ctx.workspaceDir, src);
      const archiveDigest = fs.existsSync(archiveFile) ? hash(fs.readFileSync(archiveFile)) : null;
      const shelf = await readShelf(ctx.workspaceDir, src);
      if (!shelf) {
        throw new SodaError({ sdMessage: `soda: no shelf ${src}.` });
      }
      if (archiveDigest !== hash(fs.readFileSync(archiveFile))) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Shelf ${src} changed while being read.` });
      }
      const args = ["restore", src, "-c", dst, ...(force ? ["-f"] : []), ...(keep ? ["-k"] : [])];
      const operationId = hash(JSON.stringify(["shelf", archiveDigest, args]));
      const active = readOwnershipOperation(ctx);
      if (active !== null) {
        if (dryRun) {
          throw new SodaError({ code: "OWNERSHIP_RECOVERY_REQUIRED", sdMessage: "Resume the recorded shelf restoration before previewing." });
        }
        await completeSharedRestoration(ctx, active, operationId, args, src, archiveDigest, keep);
        return shelfRestoreResult(src, dst, resolved.inferred, active.files.map((file) => ({
          depotPath: file.depotPath, action: file.afterFile?.action ??
            shelf.files.find((record) => record.depotPath === file.depotPath)?.action ?? "edit",
        })));
      }
      const head = readHeadDirect(ctx.repoRoot);
      const existingConflicts = readConflicts(ctx.workspaceDir, ctx.wtName);
      const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
      const sourcePending = hash(fs.existsSync(pendingFile) ? fs.readFileSync(pendingFile) : Buffer.alloc(0));
      const pending = readPending(ctx.workspaceDir, ctx.wtName);

      // Pass 1 rejects incomplete payloads and unsafe overwrites before touching
      // disk or pending state. A late refusal must not leave earlier files
      // half-applied or consume the only remaining shelf archive.
      const steps: {
        f: ShelfFile;
        abs: string;
        rel: string;
        outcome: MergeOutcome;
        action: ShelfFile["action"];
        haveRev: string;
        current: Buffer | null;
        checkpoint?: TextOwnershipCheckpoint;
      }[] = [];
      const conflicts: CarryConflict[] = [];
      const plannedAt = new Date().toISOString();
      for (const f of shelf.files) {
        if (f.action !== "delete" && f.content === null) {
          throw new SodaError({
            sdMessage: `soda: shelf ${src} is missing changed payload for ${depotToRepoRel(f.depotPath)}.`,
            hint: `Replace shelf ${src} with a complete archive, then retry. 'sd shelf show ${src}' lists its records.`,
          });
        }
        const abs = depotToWorkspace(f.depotPath, ctx.repoRoot);
        const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
        const current = readOwnershipWorkImage(ctx, rel);
        const theirs = readHeadWorktreeForm(ctx.repoRoot, rel);
        const ours = f.action === "delete" ? null : f.contentForm === "blob" && f.content !== null
          ? worktreeForm(ctx.repoRoot, rel, { bytes: f.content }) : f.content;
        const isPristine = current === null ? theirs === null : theirs !== null && current.equals(theirs);
        const isShelved = current !== null && ours !== null && current.equals(ours);

        // DPK orig is git blob form; theirs is checkout/smudge form. Merge only after
        // both sides share worktree form so autocrlf/LFS do not false-conflict.
        const base =
          f.orig === null ? null : worktreeForm(ctx.repoRoot, rel, { bytes: f.orig });
        const shared = pending.ownership?.[f.depotPath] !== undefined ||
          Object.entries(pending.changelists).some(([cl, changelist]) => cl !== dst &&
            changelist.files.some((file) => file.depotPath === f.depotPath)) ||
          !isPristine && !isShelved;
        let checkpoint: TextOwnershipCheckpoint | undefined;
        // -f takes shelved WIP whole-file (or delete). Default path 3-way merges
        // shelved WIP onto current HEAD so a moved base does not resurrect lines.
        // When HEAD dropped the path, restore shelved WIP as a clean add rather
        // than a modify/delete conflict — shelf is the WIP-across-sync vehicle.
        let outcome: MergeOutcome;
        if (shared) {
          if (base === null || ours === null || theirs === null || current === null ||
            base.includes(0) || ours.includes(0) || existingConflicts.conflicts.some((conflict) => conflict.path === rel)) {
            throw new SodaError({ code: "OWNERSHIP_UNRESOLVED", detail: { code: "OWNERSHIP_UNRESOLVED", path: rel }, sdMessage: `Shared shelf ownership cannot be resolved for ${rel}.` });
          }
          const input = readTextOwnershipSnapshot(ctx, f.depotPath).input;
          const live = resolveCheckpointOwnership(input);
          const saved = resolveCheckpointOwnership({
            ...input, pendingRevision: hash(JSON.stringify(["shelf-ownership", archiveDigest, src, dst])),
            basis: { kind: "whole-file", cl: dst },
            baseIdentity: { commit: null, blob: hashBlob(f.orig!, input.baseIdentity.blob.length === 64 ? "sha256" : "sha1"), digest: hash(base) }, base, work: ours,
          });
          if (live.status !== "resolved" || saved.status !== "resolved") {
            throw new SodaError({ code: "OWNERSHIP_UNRESOLVED", detail: { code: "OWNERSHIP_UNRESOLVED", path: rel }, sdMessage: `Shared shelf ownership is ambiguous for ${rel}.` });
          }
          const transported = transportBaseOwnership(saved.nextCheckpoint, live.baseIdentity, theirs);
          if (transported.status !== "transported") {
            throw new SodaError({ code: "OWNERSHIP_UNRESOLVED", detail: { code: "OWNERSHIP_UNRESOLVED", path: rel }, sdMessage: `Refusing shelf restore: the shelf overlaps the changed base for ${rel}.` });
          }
          checkpoint = composeOwnershipCheckpoints(live.nextCheckpoint, transported.checkpoint);
          outcome = { kind: "clean-write", bytes: Buffer.from(checkpoint.work, "base64") };
        } else if (force) {
          outcome =
            ours === null
              ? { kind: "clean-delete" }
              : { kind: "clean-write", bytes: ours };
        } else if (theirs === null && ours !== null && f.action === "edit") {
          outcome = { kind: "clean-write", bytes: ours };
        } else {
          outcome = mergeTips(ctx.repoRoot, {
            base,
            ours,
            theirs,
          });
        }
        const headBlob = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
        const action = f.action === "edit" && headBlob === null ? "add" : f.action;
        const haveRev = action === "add" ? "0" : headBlob ?? "0";
        steps.push({ f, abs, rel, outcome, action, haveRev, current, checkpoint });

        if (outcome.kind === "conflict") {
          conflicts.push({
            path: rel,
            cls: [dst],
            base: encodeSide(base),
            ours: encodeSide(ours),
            theirs: encodeSide(theirs),
            materialized: outcome.markerBytes.toString("base64"),
            viewFlushed: false,
            createdAt: plannedAt,
            origin: "carry",
          });
        }
      }

      const hasShared = steps.some((step) => step.checkpoint !== undefined);
      if (hasShared && conflicts.length > 0) {
        throw new SodaError({ code: "OWNERSHIP_UNRESOLVED", detail: { code: "OWNERSHIP_UNRESOLVED" }, sdMessage: "A shared shelf must resolve completely before restoration." });
      }

      if (dryRun) {
        return new StructuredResult("shelf restore", [
          {
            dryRun: true,
            explain: cmdOpts.explain !== undefined,
            force,
            id: src,
            cl: dst,
            inferred: resolved.inferred,
            fileCount: steps.length,
            paths: steps.map((s) => depotToRepoRel(s.f.depotPath)),
            plan: steps.map((s) => ({
              path: depotToRepoRel(s.f.depotPath),
              action: s.action,
              outcome: s.outcome.kind,
              reason:
                cmdOpts.explain !== undefined
                  ? `planned ${s.outcome.kind} ${depotToRepoRel(s.f.depotPath)} into ${dst}${force && s.checkpoint === undefined ? " (-f whole-file)" : ""}`
                  : undefined,
            })),
            conflictCount: conflicts.length,
            reason: steps.length === 0 ? "no files would be restored" : undefined,
          },
        ]);
      }

      if (hasShared) {
        const after = structuredClone(pending);
        ensureChangelist(after, dst);
        applyShelfBlockMetadata(after.changelists[dst], shelf.provenance);
        const metadata = { ...after.changelists[dst] };
        Reflect.deleteProperty(metadata, "files");
        const files: OwnershipTransitionPreparation["files"] = steps.map((step) => {
          const beforeCheckpoint = pending.ownership?.[step.f.depotPath] ?? null;
          const beforeOwners = Object.entries(pending.changelists).filter(([, cl]) =>
            cl.files.some((file) => file.depotPath === step.f.depotPath)).map(([cl]) => cl);
          const afterCheckpoint = step.checkpoint ?? null;
          const file: OwnershipTransitionPreparation["files"][number] = {
            path: step.rel, depotPath: step.f.depotPath, beforeCheckpoint, afterCheckpoint, beforeOwners,
            afterOwners: afterCheckpoint === null ? [dst] : [...checkpointChangelists(afterCheckpoint)],
            workBefore: step.current,
            write: { before: step.current, after: step.outcome.kind === "clean-write" ? step.outcome.bytes : null },
          };
          if (beforeOwners.length === 0) {
            file.afterFile = {
              workspacePath: step.abs, depotPath: step.f.depotPath, action: step.action, type: step.f.type,
              haveRev: step.haveRev, openedAt: plannedAt,
            };
          }
          return file;
        });
        assertShelfDigest(ctx, src, archiveDigest);
        const transition = await stageOwnershipOperation(ctx, {
          operationId, command: "shelf", args, sourcePending, stagedPending: ownershipPendingRevision(pending),
          head: { sha: head.sha, ref: head.ref }, refs: [], files, operation: { afterChangelists: { [dst]: metadata } },
        });
        await completeSharedRestoration(ctx, transition, operationId, args, src, archiveDigest, keep);
        return shelfRestoreResult(src, dst, resolved.inferred, steps.map((step) => ({ depotPath: step.f.depotPath, action: step.action })));
      }

      // Pass 2: every file passed the guard and every merge was classified. Apply
      // the worktree only after the complete shelf has been preflighted.
      for (const { abs, outcome } of steps) {
        if (outcome.kind === "clean-write") {
          fs.mkdirSync(path.dirname(abs), { recursive: true });
          fs.writeFileSync(abs, outcome.bytes);
        } else if (outcome.kind === "clean-delete") {
          fs.rmSync(abs, { force: true });
        }
      }

      if (conflicts.length > 0) {
        const carriedConflicts = [...existingConflicts.conflicts, ...conflicts];
        // Persist the structured conflict before its marker bytes reach the
        // worktree. A false viewFlushed value is durable crash evidence.
        writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
          version: existingConflicts.version,
          conflicts: carriedConflicts,
        });
        for (const { abs, outcome } of steps) {
          if (outcome.kind === "conflict") {
            fs.mkdirSync(path.dirname(abs), { recursive: true });
            fs.writeFileSync(abs, outcome.markerBytes);
          }
        }
        writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
          version: existingConflicts.version,
          conflicts: [
            ...existingConflicts.conflicts,
            ...conflicts.map((conflict) => ({ ...conflict, viewFlushed: true })),
          ],
        });
      }

      // Pass 3: the worktree and any carried-conflict record are durable. Record
      // every restored path with the blob at the current HEAD as its pending have.
      const rs = new ResultSet("shelf restore");
      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
        ensureChangelist(state, dst);
        applyShelfBlockMetadata(state.changelists[dst], shelf.provenance);
        const now = new Date().toISOString();
        for (const { f, abs, action, haveRev } of steps) {
          state.changelists[dst].files.push({
            workspacePath: abs,
            depotPath: f.depotPath,
            action,
            type: f.type,
            haveRev,
            openedAt: now,
          });
          state.changelists[dst].updatedAt = now;

          rs.addRecord(
            [
              { tag: "path", value: depotToRepoRel(f.depotPath) },
              { tag: "action", value: action },
              { tag: "cl", value: dst },
              { tag: "id", value: src },
              { tag: "inferred", value: resolved.inferred },
            ],
            `${f.depotPath} - restored from shelf into change ${dst}`,
          );
        }
      });

      // Pop by default: the content is now safely reopened in the target CL, so
      // consume the shelf as a one-way transform. Runs only after mutatePending
      // returns, so a preflight refusal or a mutation failure leaves the shelf
      // intact. Skipped when -k asks to retain the shelf. deleteShelf locks
      // the shelves dir, a different target from the workspace lock this mutation
      // already holds, so it does not re-enter.
      if (!keep) {
        await deleteShelf(ctx.workspaceDir, src);
        removeManifestEntry(ctx.workspaceDir, src);
      }

      return rs;
    };

    if (dryRun) {
      return runReadCommand("shelf", globals, body);
    }
    return runCommand("shelf", globals, (ctx) => guardedMutation(ctx.workspaceDir, ctx.wtName, "restoring shelf",
      () => withLock(ctx.workspaceDir, () => body(ctx))), { ownershipRecoveryAccess: "inspect" });
  };
}

function hash(bytes: Buffer | string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

async function completeSharedRestoration(
  ctx: SdContext,
  transition: OwnershipTransition,
  operationId: string,
  args: string[],
  id: string,
  archiveDigest: string,
  keep: boolean,
): Promise<void> {
  try {
    assertShelfDigest(ctx, id, archiveDigest);
    await resumeOwnershipOperation(ctx, { operationId, command: "shelf", args });
    for (const file of transition.files) {
      const current = readOwnershipWorkImage(ctx, file.path);
      if ((current === null ? null : hash(current)) !== file.write?.after) {
        throw new SodaError({
          code: "OWNERSHIP_CHANGED", detail: { code: "OWNERSHIP_CHANGED", path: file.path },
          sdMessage: `Work changed before shelf consumption for ${file.path}.`,
          hint: "Keep the shelf and inspect the newer work before restoring again.",
        });
      }
    }
    if (!keep) {
      await deleteShelf(ctx.workspaceDir, id, archiveDigest);
      removeManifestEntry(ctx.workspaceDir, id);
    }
  } catch (error) {
    if (error instanceof SodaError) {
      throw error;
    }
    throw new SodaError({
      code: "OWNERSHIP_RECOVERY_REQUIRED",
      sdMessage: `Shelf ${id} restoration stopped: ${error instanceof Error ? error.message : String(error)}`,
      hint: `Keep the shelf and work intact. Retry 'sd shelf ${args.map((arg) => JSON.stringify(arg)).join(" ")}'.`,
      detail: { code: "OWNERSHIP_RECOVERY_REQUIRED", operationId, command: "shelf", args },
    });
  }
}

function assertShelfDigest(ctx: SdContext, id: string, digest: string): void {
  if (hash(fs.readFileSync(shelfPath(ctx.workspaceDir, id))) !== digest) {
    throw new SodaError({ code: "OWNERSHIP_CHANGED", detail: { code: "OWNERSHIP_CHANGED" }, sdMessage: `Shelf ${id} changed before restoration.` });
  }
}

function shelfRestoreResult(id: string, cl: string, inferred: boolean, files: Array<{ depotPath: string; action: ShelfFile["action"] }>): ResultSet {
  const result = new ResultSet("shelf restore");
  for (const file of files) {
    result.addRecord([
      { tag: "path", value: depotToRepoRel(file.depotPath) }, { tag: "action", value: file.action },
      { tag: "cl", value: cl }, { tag: "id", value: id }, { tag: "inferred", value: inferred },
    ], `${file.depotPath} - restored from shelf into change ${cl}`);
  }
  return result;
}

function encodeSide(bytes: Buffer | null): string | null {
  return bytes === null ? null : bytes.toString("base64");
}

function applyShelfBlockMetadata(changelist: PendingChangelist, provenance: Record<string, string> | undefined): void {
  if (!provenance?.BlockedOperations?.split(",").map((operation) => operation.trim()).includes("submit")) {
    return;
  }
  const blocks = (changelist.blocks ?? []).filter((block) => block.op !== "submit");
  const submitBlock: PendingChangelistBlock = { op: "submit" };
  if (provenance.BlockSubmitReason) {
    submitBlock.reason = provenance.BlockSubmitReason;
  }
  blocks.push(submitBlock);
  changelist.blocks = blocks;
}
