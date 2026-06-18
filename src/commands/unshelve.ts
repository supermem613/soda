import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { ensureChangelist, mutatePending } from "../sidecar/pending.js";
import { readShelfMeta, shelfFileContent } from "../sidecar/shelves.js";
import { catBlob, lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd unshelve -s <source-cl> [-c <target-cl>] — restore shelved files.
 *
 * Copies blob content back into the workspace and adds entries to the
 * target pending CL.
 *
 * Safety guard: refuses to overwrite a workspace file only when it carries
 * real WIP (workspace differs from have-rev AND from shelf). A pristine
 * workspace file at have-rev is safe to overwrite even when its content
 * happens to differ from the shelved version. This avoids spurious refusals
 * for the common case of unshelving onto a clean workspace.
 */
export function registerUnshelve(globals: SdGlobalOpts) {
  return async (cmdOpts: { s?: string; c?: string }) => {
    return runCommand("unshelve", globals, async (ctx) => {
      if (!cmdOpts.s) {
        throw new SodaError({ sdMessage: "soda: -s <source-cl> is required." });
      }
      const src = cmdOpts.s;
      const dst = cmdOpts.c ?? DEFAULT_CL;
      if (!isValidPendingClName(dst)) {
        throw invalidPendingClName(dst);
      }
      const meta = readShelfMeta(ctx.repoId, src);
      if (!meta) {
        throw new SodaError({ sdMessage: `soda: no shelf for change ${src}.` });
      }
      const head = readHeadDirect(ctx.repoRoot);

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
              // Workspace differs from shelf. Only refuse when the
              // workspace also differs from have-rev, i.e., there's real
              // WIP that would be lost.
              const rel = path.relative(ctx.repoRoot, abs).split("\\").join("/");
              const haveBlob = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
              const haveContent = haveBlob ? catBlob(haveBlob, ctx.repoRoot) : null;
              const isPristine = haveContent !== null && current.equals(haveContent);
              if (!isPristine) {
                throw new SodaError({
                  sdMessage: `soda: workspace file ${f.depotPath} differs from shelf and has local edits; refusing to overwrite.`,
                  hint: "Move the local file aside or revert it, then re-run unshelve.",
                });
              }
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
              { tag: "path", value: depotToRepoRel(f.depotPath) },
              { tag: "action", value: f.action },
              { tag: "cl", value: dst },
            ],
            `${f.depotPath} - unshelved into change ${dst}`,
          );
        }
      });

      return rs;
    });
  };
}
