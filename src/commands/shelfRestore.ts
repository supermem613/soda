import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runMutatingCommand } from "../runtime.js";
import { ensureChangelist, mutatePending } from "../workspace/pending.js";
import { readShelf, type ShelfFile } from "../workspace/shelves.js";
import { catBlob, lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import type { PendingChangelist, PendingChangelistBlock, SdGlobalOpts } from "../domain/types.js";

/**
 * sd shelf restore <source-cl> [-c <target-cl>] — restore a shelf DPK.
 *
 * Reads <repo>/.sd/shelves/<source>.dpk, writes each shelved file's
 * content back into the workspace, and adds entries to the target pending CL.
 *
 * Safety guard: refuses to overwrite a workspace file only when it carries
 * real WIP (workspace differs from have-rev AND from shelf). A pristine
 * workspace file at have-rev is safe to overwrite even when its content
 * happens to differ from the shelved version. This avoids spurious refusals
 * for the common case of unshelving onto a clean workspace.
 */
export function registerShelfRestore(globals: SdGlobalOpts) {
  return async (sourceCl: string, cmdOpts: { c?: string }) => {
    return restoreShelf(globals, sourceCl, cmdOpts.c);
  };
}

function restoreShelf(globals: SdGlobalOpts, sourceCl: string | undefined, targetCl: string | undefined) {
  return runMutatingCommand("shelf", globals, "restoring shelf", async (ctx) => {
    if (!sourceCl) {
      throw new SodaError({ sdMessage: "soda: -s <source-cl> is required." });
    }
    const src = sourceCl;
    const dst = targetCl ?? DEFAULT_CL;
    if (!isValidPendingClName(dst)) {
      throw invalidPendingClName(dst);
    }
    const shelf = await readShelf(ctx.workspaceDir, src);
    if (!shelf) {
      throw new SodaError({ sdMessage: `soda: no shelf for change ${src}.` });
    }
    const head = readHeadDirect(ctx.repoRoot);

    // Pass 1: validate every file against the three-way overwrite guard
    // before touching disk or the workspace. A late conflict must not leave
    // earlier files half-applied, so all refusals fire before any write.
    const steps: { f: ShelfFile; abs: string }[] = [];
    for (const f of shelf.files) {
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
          const haveContent = haveBlob ? catBlob(haveBlob, ctx.repoRoot) : null;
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
        if (f.action !== "delete" && f.content) {
          fs.mkdirSync(path.dirname(abs), { recursive: true });
          fs.writeFileSync(abs, f.content);
        }
        state.changelists[dst].files.push({
          workspacePath: abs,
          depotPath: f.depotPath,
          action: f.action,
          type: f.type,
          haveRev: "0",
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
