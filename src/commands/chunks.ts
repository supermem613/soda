import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runReadCommand, toDepotPath } from "../runtime.js";
import { previewAutoDiscoveredPending } from "../reconcile/autoDiscovery.js";
import { findOpenedFile, readPending } from "../workspace/pending.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { chunkViews } from "../chunks/ownership.js";
import { DEFAULT_CL, type OpenedFile, type SdGlobalOpts } from "../domain/types.js";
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
      const rs = new ResultSet("chunks");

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
        const rel = path.relative(ctx.repoRoot, f.workspacePath).split(path.sep).join("/");
        const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
        if (headBytes === null || !fs.existsSync(f.workspacePath)) {
          continue;
        }
        const workBytes = fs.readFileSync(f.workspacePath);
        const assignments = pending.chunkOwnership?.[depot] ?? [];
        const fallbackCl = assignments.length > 0
          ? DEFAULT_CL
          : findOpenedFile(pending, f.workspacePath)?.cl ?? DEFAULT_CL;
        const repoRel = depotToRepoRel(depot);
        for (const c of chunkViews(headBytes, workBytes, assignments, fallbackCl)) {
          rs.addRecord(
            [
              { tag: "path", value: repoRel },
              { tag: "index", value: c.index },
              { tag: "worktreeStart", value: c.worktreeStart },
              { tag: "worktreeLines", value: c.worktreeLines },
              { tag: "headStart", value: c.headStart },
              { tag: "headLines", value: c.headLines },
              { tag: "cl", value: c.cl },
            ],
            `${repoRel}:${c.worktreeStart}` +
              (c.worktreeLines > 1 ? `-${c.worktreeStart + c.worktreeLines - 1}` : "") +
              ` - change ${c.cl}`,
          );
        }
      }
      return rs;
    });
  };
}
