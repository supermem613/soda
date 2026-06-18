import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath, repoRelative, depotToRepoRel } from "../runtime.js";
import { catBlob, lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd print [-q] <files...> — output file contents at a revision.
 * Always prints HEAD content of named files.
 */
export function registerPrint(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { q?: boolean }) => {
    return runCommand("print", globals, async (ctx) => {
      const rs = new ResultSet("print");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        throw new SodaError({ sdMessage: "soda: HEAD is unborn." });
      }
      for (const f of files) {
        const abs = resolveFileArg(f, ctx);
        const rel = repoRelative(abs, ctx);
        const depot = toDepotPath(abs, ctx);
        const blob = lookupBlobAt(head.sha, rel, ctx.repoRoot);
        if (!blob) {
          rs.addRecord(
            [{ tag: "error", value: `${depot} - no such file in depot` }],
            `${depot} - no such file in depot`,
          );
          continue;
        }
        const content = catBlob(blob, ctx.repoRoot).toString("utf8");
        const header = cmdOpts.q ? "" : `${depot}#head - ${blob.substring(0, 7)}\n`;
        rs.addRecord([{ tag: "path", value: depotToRepoRel(depot) }, { tag: "content", value: content }], header + content);
      }
      return rs;
    });
  };
}
