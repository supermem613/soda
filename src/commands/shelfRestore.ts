import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runMutatingCommand } from "../runtime.js";
import { ensureChangelist, mutatePending } from "../workspace/pending.js";
import { readShelf, deleteShelf, type ShelfFile } from "../workspace/shelves.js";
import { worktreeForm, writeWorktreeFiltered } from "../git/materialize.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { removeManifestEntry } from "../workspace/shelfManifest.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import type { PendingChangelist, PendingChangelistBlock, SdGlobalOpts } from "../domain/types.js";

/**
 * sd shelf restore <id> [-c <target-cl>] [--keep] — restore a shelf by id.
 *
 * Reads <repo>/.sd/shelves/<id>.dpk, writes each shelved file's content back
 * into the workspace, and adds entries to the target pending CL. Restore is a
 * one-way transform by default: once the content is safely reopened in the
 * target CL, the shelf is consumed (popped) so nothing is left behind. Pass
 * --keep to apply the shelf without consuming it.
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

    // Pass 1 rejects incomplete payloads and unsafe overwrites before touching
    // disk or pending state. A late refusal must not leave earlier files
    // half-applied or consume the only remaining shelf archive.
    const steps: { f: ShelfFile; abs: string }[] = [];
    for (const f of shelf.files) {
      if (f.action !== "delete" && f.content === null) {
        throw new SodaError({
          sdMessage: `soda: shelf ${src} is missing changed payload for ${depotToRepoRel(f.depotPath)}.`,
          hint: `Replace shelf ${src} with a complete archive, then retry. 'sd shelf show ${src}' lists its records.`,
        });
      }
      const abs = depotToWorkspace(f.depotPath, ctx.repoRoot);
      if (fs.existsSync(abs) && f.action !== "delete") {
        const current = fs.readFileSync(abs);
        const shelved = f.content;
        if (shelved && !current.equals(shelved)) {
          // Workspace differs from shelf. Only refuse when the workspace
          // also differs from have-rev, i.e., there's real WIP that would
          // be lost.
          const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
          const haveBlob = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
          const haveContent = haveBlob ? worktreeForm(ctx.repoRoot, rel, { blobSha: haveBlob }) : null;
          const isPristine = haveContent !== null && current.equals(haveContent);
          if (!isPristine) {
            throw new SodaError({
              sdMessage: `soda: workspace file ${f.depotPath} differs from shelf and has local edits; refusing to overwrite.`,
              hint: "Move the local file aside or revert it, then re-run shelf restore.",
            });
          }
        }
      }
      steps.push({ f, abs });
    }

    // Pass 2: every file passed the guard. Restore content and record the
    // workspace entries under the target CL.
    const rs = new ResultSet("shelf restore");
    await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
      ensureChangelist(state, dst);
      applyShelfBlockMetadata(state.changelists[dst], shelf.provenance);
      const now = new Date().toISOString();
      for (const { f, abs } of steps) {
        const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
        if (f.action !== "delete" && f.content) {
          fs.mkdirSync(path.dirname(abs), { recursive: true });
          writeWorktreeFiltered(ctx.repoRoot, rel, { bytes: f.content });
        }
        // Record the real HEAD have-revision so a later revert can rebuild HEAD
        // content. An added file has no HEAD blob, so it keeps "0". Edit and
        // delete resolve the HEAD blob sha and fall back to "0" when the file is
        // absent at HEAD, letting revert's workspace==HEAD path handle it.
        const headBlob =
          head.sha && f.action !== "add" ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
        const haveRev = headBlob ?? "0";
        state.changelists[dst].files.push({
          workspacePath: abs,
          depotPath: f.depotPath,
          action: f.action,
          type: f.type,
          haveRev,
          openedAt: now,
        });
        state.changelists[dst].updatedAt = now;

        rs.addRecord(
          [
            { tag: "path", value: depotToRepoRel(f.depotPath) },
            { tag: "action", value: f.action },
            { tag: "cl", value: dst },
          ],
          `${f.depotPath} - restored from shelf into change ${dst}`,
        );
      }
    });

    // Pop by default: the content is now safely reopened in the target CL, so
    // consume the shelf as a one-way transform. Runs only after mutatePending
    // returns, so a preflight refusal or a mutation failure leaves the shelf
    // intact. Skipped when --keep asks to retain the shelf. deleteShelf locks
    // the shelves dir, a different target from the workspace lock this mutation
    // already holds, so it does not re-enter.
    if (!keep) {
      await deleteShelf(ctx.workspaceDir, src);
      removeManifestEntry(ctx.workspaceDir, src);
    }

    return rs;
  });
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
