import { fs } from "../platform/hostFs.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, resolveFileArg, runReadCommand, toDepotPath } from "../runtime.js";
import { previewAutoDiscoveredPending } from "../reconcile/autoDiscovery.js";
import { readPending } from "../workspace/pending.js";
import { checkpointChunkViews, resolveCheckpointOwnership, type CheckpointChunkView } from "../chunks/ownership.js";
import { readTextOwnershipSnapshot } from "../chunks/store.js";
import type { OpenedFile, SdGlobalOpts } from "../domain/types.js";
import { expandPathArgs, type OpenedRef } from "./pathargs.js";
import { invocationWorkingDir } from "./pathPolicy.js";

/**
 * sd chunks [<file>] — list the per-chunk ownership model of opened text files.
 *
 * The structured read that pairs with the `sd chunk` write: for every change
 * chunk of an opened, edited text file it reports the worktree line range, the
 * HEAD anchor, and the owning changelist (the whole-file owner when unsplit,
 * default for an unassigned split remainder). A visual layer renders these and
 * feeds the worktree range back into `sd chunk -c <cl> <file>:<a>-<b>`. Only
 * edit-on-text files appear: adds, deletes, and binaries are whole-file and
 * have no sub-file chunks.
 */
export function registerChunks(globals: SdGlobalOpts) {
  return async (file: string | undefined) => {
    return runReadCommand("chunks", globals, async (ctx) => {
      // Read-only runners skip auto-discovery, so a raw worktree edit is folded
      // in as an overlay here instead of being persisted into pending state.
      const pending = previewAutoDiscoveredPending(
        readPending(ctx.workspaceDir, ctx.wtName),
        ctx.repoRoot,
        undefined,
        undefined,
        { persistExplicitRebase: false },
      ).pending;
      const rows: Array<CheckpointChunkView & { path: string }> = [];

      // One entry per opened text file. A chunk-split file is opened in several
      // CLs at once, so dedupe by depot path and resolve ownership from the
      // file's full assignment list rather than per-CL membership.
      const byDepot = new Map<string, OpenedFile>();
      for (const ch of Object.values(pending.changelists)) {
        for (const f of ch.files) {
          if (f.action === "edit" && f.type === "text" && !byDepot.has(f.depotPath)) {
            byDepot.set(f.depotPath, f);
          }
        }
      }
      const filterDepots = new Set<string>();
      if (file) {
        const openedRefs: OpenedRef[] = [...byDepot.values()].map((opened) => ({
          rel: depotToRepoRel(opened.depotPath),
          abs: opened.workspacePath,
        }));
        const { expanded, unmatched } = expandPathArgs([file], openedRefs, invocationWorkingDir(ctx.globals));
        if (unmatched.length > 0) {
          throw new Error(`soda: no opened files match ${unmatched.join(", ")}`);
        }
        for (const expandedPath of expanded) {
          filterDepots.add(toDepotPath(resolveFileArg(expandedPath, ctx), ctx));
        }
      }

      for (const [depot, f] of byDepot) {
        if (filterDepots.size > 0 && !filterDepots.has(depot)) {
          continue;
        }
        if (!fs.existsSync(f.workspacePath)) {
          continue;
        }
        const repoRel = depotToRepoRel(depot);
        const resolution = resolveCheckpointOwnership(readTextOwnershipSnapshot(ctx, depot).input);
        for (const c of checkpointChunkViews(resolution)) {
          rows.push({ path: repoRel, ...c });
        }
      }
      return new StructuredResult("chunks", rows);
    });
  };
}
