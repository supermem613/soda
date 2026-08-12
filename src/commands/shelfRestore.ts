import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runMutatingCommand } from "../runtime.js";
import { ensureChangelist, mutatePending } from "../workspace/pending.js";
import { readShelf, deleteShelf, type ShelfFile } from "../workspace/shelves.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { mergeTips, type MergeOutcome } from "../merge/mergeTips.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { removeManifestEntry } from "../workspace/shelfManifest.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import type { CarryConflict, PendingChangelist, PendingChangelistBlock, SdGlobalOpts } from "../domain/types.js";

/**
 * sd shelf restore <id> [-c <target-cl>] [-k] — restore a shelf by id.
 *
 * Reads <repo>/.sd/shelves/<id>.dpk, writes each shelved file's content back
 * into the workspace, and adds entries to the target pending CL. Restore is a
 * one-way transform by default: once the content is safely reopened in the
 * target CL, the shelf is consumed (popped) so nothing is left behind. Pass
 * -k to apply the shelf without consuming it.
 *
 * Safety guard: refuses to overwrite a workspace file only when it carries
 * real WIP (workspace differs from have-rev AND from shelf). A pristine
 * workspace file at have-rev is safe to overwrite even when its content
 * happens to differ from the shelved version. This avoids spurious refusals
 * for the common case of unshelving onto a clean workspace.
 *
 * The pop runs only after the restore mutation fully succeeds, so any refusal
 * or failure leaves the shelf intact and the workspace untouched.
 */
export function registerShelfRestore(globals: SdGlobalOpts) {
  return async (id: string, cmdOpts: { c?: string; keep?: boolean }) => {
    return restoreShelf(globals, id, cmdOpts.c, cmdOpts.keep === true);
  };
}

function restoreShelf(globals: SdGlobalOpts, id: string | undefined, targetCl: string | undefined, keep: boolean) {
  return runMutatingCommand("shelf", globals, "restoring shelf", async (ctx) => {
    if (!id) {
      throw new SodaError({ sdMessage: "soda: a shelf id is required." });
    }
    const src = id;
    const dst = targetCl ?? DEFAULT_CL;
    if (!isValidPendingClName(dst)) {
      throw invalidPendingClName(dst);
    }
    const shelf = await readShelf(ctx.workspaceDir, src);
    if (!shelf) {
      throw new SodaError({ sdMessage: `soda: no shelf ${src}.` });
    }
    const head = readHeadDirect(ctx.repoRoot);
    const existingConflicts = readConflicts(ctx.workspaceDir, ctx.wtName);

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
      const current = fs.existsSync(abs) ? fs.readFileSync(abs) : null;
      const theirs = readHeadWorktreeForm(ctx.repoRoot, rel);
      const ours = f.action === "delete" ? null : f.content;
      const isPristine = current === null ? theirs === null : theirs !== null && current.equals(theirs);
      const isShelved = current !== null && ours !== null && current.equals(ours);
      if (current !== null && !isPristine && !isShelved) {
        throw new SodaError({
          sdMessage: `soda: workspace file ${f.depotPath} differs from shelf and has local edits; refusing to overwrite.`,
          hint: "Move the local file aside or revert it, then re-run shelf restore.",
        });
      }

      const outcome = mergeTips(ctx.repoRoot, {
        base: f.orig,
        ours,
        theirs,
      });
      const headBlob = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
      const action = f.action === "edit" && headBlob === null ? "add" : f.action;
      const haveRev = action === "add" ? "0" : headBlob ?? "0";
      steps.push({ f, abs, rel, outcome, action, haveRev });

      if (outcome.kind === "conflict") {
        conflicts.push({
          path: rel,
          cls: [dst],
          base: encodeSide(f.orig),
          ours: encodeSide(ours),
          theirs: encodeSide(theirs),
          materialized: outcome.markerBytes.toString("base64"),
          viewFlushed: false,
          createdAt: plannedAt,
          origin: "carry",
        });
      }
    }

    // Pass 2: every file passed the guard and every merge was classified. Apply
    // the worktree only after the complete shelf has been preflighted.
    for (const { abs, rel, outcome } of steps) {
      if (outcome.kind === "clean-write") {
        fs.mkdirSync(path.dirname(abs), { recursive: true });
        fs.writeFileSync(abs, outcome.bytes);
      } else if (outcome.kind === "clean-delete") {
        fs.rmSync(abs, { force: true });
      }
    }

    const carriedConflicts = [...existingConflicts.conflicts, ...conflicts];
    if (conflicts.length > 0) {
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
  });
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
