import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { mutatePending, normalizePath } from "../sidecar/pending.js";
import { fileNotOpened } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd revert [-c <cl>] file... — un-open files. Removes entries from sidecar.
 * MVP: does NOT restore file content for edits (the file in the workspace
 * remains as it was on disk). v1 will optionally restore the have-revision
 * via cat-file.
 *
 * SD semantics: revert removes the file from the pending CL and discards
 * the workspace change. We log a warning that workspace contents are not
 * automatically restored in this release.
 */
export function registerRevert(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string }) => {
    return runCommand("revert", globals, async (ctx) => {
      const filterCl = cmdOpts.c;
      const rs = new ResultSet("revert");

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        for (const f of files) {
          const abs = resolveFileArg(f, ctx);
          const depot = toDepotPath(abs, ctx);
          const norm = normalizePath(abs);

          let removed = false;
          for (const [cl, ch] of Object.entries(state.changelists)) {
            if (filterCl && cl !== filterCl) {
              continue;
            }
            const before = ch.files.length;
            ch.files = ch.files.filter((file) => normalizePath(file.workspacePath) !== norm);
            if (ch.files.length !== before) {
              ch.updatedAt = new Date().toISOString();
              removed = true;
              rs.addRecord(
                [
                  { tag: "depotFile", value: depot },
                  { tag: "action", value: "reverted" },
                  { tag: "change", value: cl },
                ],
                `${depot}#head - was edit, reverted`,
              );
            }
          }
          if (!removed) {
            throw fileNotOpened(depot);
          }
        }

        // Always retain "default" CL even if emptied.
        if (!state.changelists[DEFAULT_CL]) {
          state.changelists[DEFAULT_CL] = {
            description: "",
            files: [],
            createdAt: new Date().toISOString(),
            updatedAt: new Date().toISOString(),
          };
        }
      });

      if (!rs.isEmpty()) {
        rs.addRecord(
          [
            {
              tag: "note",
              value: "Workspace contents were NOT automatically restored. Use 'git checkout -- <file>' to restore.",
            },
          ],
          "note: workspace contents were NOT restored. Use 'git checkout -- <file>' to restore.",
        );
      }
      return rs;
    });
  };
}
