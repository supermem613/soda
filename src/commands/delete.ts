import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath, repoRelative } from "../runtime.js";
import { fileAlreadyOpened, invalidPendingClName } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending } from "../sidecar/pending.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd delete [-c <cl>] file... — open file(s) for deletion.
 * Does not remove file from disk; submit handles actual removal.
 */
export function registerDelete(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string }) => {
    return runCommand("delete", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      if (!isValidPendingClName(cl)) {
        throw invalidPendingClName(cl);
      }
      const rs = new ResultSet("delete");
      const head = readHeadDirect(ctx.repoRoot);

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        ensureChangelist(state, cl);
        for (const f of files) {
          const abs = resolveFileArg(f, ctx);
          const depot = toDepotPath(abs, ctx);
          const existing = findOpenedFile(state, abs);
          if (existing) {
            throw fileAlreadyOpened(depotToRepoRel(depot), existing.file.action, existing.cl);
          }

          const rel = repoRelative(abs, ctx);
          const haveRev = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
          if (!haveRev) {
            rs.addRecord(
              [{ tag: "warning", value: `${depot} - file(s) not on client.` }],
              `${depot} - file(s) not on client.`,
            );
            continue;
          }

          state.changelists[cl].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "delete",
            type: "text",
            haveRev,
            openedAt: new Date().toISOString(),
          });
          state.changelists[cl].updatedAt = new Date().toISOString();

          rs.addRecord(
            [
              { tag: "path", value: depotToRepoRel(depot) },
              { tag: "action", value: "delete" },
              { tag: "cl", value: cl },
            ],
            `${depot}#head - opened for delete`,
          );
        }
      });
      return rs;
    });
  };
}
