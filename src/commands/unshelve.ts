import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { ensureChangelist, mutatePending } from "../sidecar/pending.js";
import { readShelfMeta, shelfFileContent } from "../sidecar/shelves.js";
import { SodaError } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd unshelve -s <source-cl> [-c <target-cl>] — restore shelved files.
 *
 * Copies blob content back into the workspace and adds entries to the
 * target pending CL. If a target file already exists with different
 * content, refuses with an error. (No silent overwrite.)
 */
export function registerUnshelve(globals: SdGlobalOpts) {
  return async (cmdOpts: { s?: string; c?: string }) => {
    return runCommand("unshelve", globals, async (ctx) => {
      if (!cmdOpts.s) {
        throw new SodaError({ sdMessage: "soda: -s <source-cl> is required." });
      }
      const src = cmdOpts.s;
      const dst = cmdOpts.c ?? DEFAULT_CL;
      const meta = readShelfMeta(ctx.repoId, src);
      if (!meta) {
        throw new SodaError({ sdMessage: `soda: no shelf for change ${src}.` });
      }

      const rs = new ResultSet("unshelve");

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        ensureChangelist(state, dst);
        for (const f of meta.files) {
          const abs = f.workspacePath;
          const exists = fs.existsSync(abs);
          if (exists && f.action !== "delete") {
            const current = fs.readFileSync(abs);
            const shelved = shelfFileContent(ctx.repoId, src, f.depotPath);
            if (shelved && !current.equals(shelved)) {
              throw new SodaError({
                sdMessage: `soda: workspace file ${f.depotPath} differs from shelf; refusing to overwrite.`,
                hint: "Move the local file aside or revert it, then re-run unshelve.",
              });
            }
          }
          if (f.action !== "delete") {
            const shelved = shelfFileContent(ctx.repoId, src, f.depotPath);
            if (shelved) {
              fs.mkdirSync(path.dirname(abs), { recursive: true });
              fs.writeFileSync(abs, shelved);
            }
          }
          state.changelists[dst].files.push({
            workspacePath: abs,
            depotPath: f.depotPath,
            action: f.action,
            type: f.type,
            haveRev: "0",
            openedAt: new Date().toISOString(),
          });
          state.changelists[dst].updatedAt = new Date().toISOString();

          rs.addRecord(
            [
              { tag: "depotFile", value: f.depotPath },
              { tag: "action", value: f.action },
              { tag: "change", value: dst },
            ],
            `${f.depotPath} - unshelved into change ${dst}`,
          );
        }
      });

      return rs;
    });
  };
}
