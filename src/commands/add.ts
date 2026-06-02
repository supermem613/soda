import { ResultSet } from "../domain/ResultSet.js";
import { fileExists, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { fileAlreadyOpened } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending } from "../sidecar/pending.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { detectFileType } from "./edit.js";

/**
 * sd add [-c <cl>] file... — open file(s) for add. File must exist on disk.
 * Does NOT touch git index.
 */
export function registerAdd(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string }) => {
    return runCommand("add", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      const rs = new ResultSet("add");

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        ensureChangelist(state, cl);
        for (const f of files) {
          const abs = resolveFileArg(f, ctx);
          const depot = toDepotPath(abs, ctx);
          if (!fileExists(abs)) {
            rs.addRecord(
              [{ tag: "warning", value: `${depot} - missing, assuming text` }],
              `${depot} - missing, can't be added`,
            );
            continue;
          }

          const existing = findOpenedFile(state, abs);
          if (existing) {
            throw fileAlreadyOpened(depot, existing.file.action, existing.cl);
          }

          state.changelists[cl].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "add",
            type: detectFileType(abs),
            haveRev: "0",
            openedAt: new Date().toISOString(),
          });
          state.changelists[cl].updatedAt = new Date().toISOString();

          rs.addRecord(
            [
              { tag: "depotFile", value: depot },
              { tag: "action", value: "add" },
              { tag: "change", value: cl },
            ],
            `${depot}#1 - opened for add`,
          );
        }
      });
      return rs;
    });
  };
}
