import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { readPending } from "../workspace/pending.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { chunkViews } from "../chunks/ownership.js";
import type { OpenedFile, SdGlobalOpts } from "../domain/types.js";

/**
 * sd chunks [<file>] — list the per-chunk ownership model of opened text files.
 *
 * The structured read that pairs with the `sd chunk` write: for every change
 * chunk of an opened, edited text file it reports the worktree line range, the
 * HEAD anchor, and the owning changelist (default when unassigned). A visual
 * layer renders these and feeds the worktree range back into `sd chunk -c <cl>
 * <file>:<a>-<b>`. Only edit-on-text files appear: adds, deletes, and binaries
 * are whole-file and have no sub-file chunks.
 */
export function registerChunks(globals: SdGlobalOpts) {
  return async (file: string | undefined) => {
    return runCommand("chunks", globals, async (ctx) => {
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const rs = new ResultSet("chunks");

      const filterDepot = file ? toDepotPath(resolveFileArg(file, ctx), ctx) : undefined;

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

      for (const [depot, f] of byDepot) {
        if (filterDepot && depot !== filterDepot) {
          continue;
        }
        const rel = path.relative(ctx.repoRoot, f.workspacePath).split(path.sep).join("/");
        const headBytes = readHeadBlob(ctx.repoRoot, rel);
        if (headBytes === null || !fs.existsSync(f.workspacePath)) {
          continue;
        }
        const workBytes = fs.readFileSync(f.workspacePath);
        const assignments = pending.chunkOwnership?.[depot] ?? [];
        const repoRel = depotToRepoRel(depot);
        for (const c of chunkViews(headBytes, workBytes, assignments)) {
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
