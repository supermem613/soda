import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runReadCommand, repoRelative, depotToRepoRel } from "../runtime.js";
import { catBlob, lookupBlobAt } from "../git/plumbing.js";
import { splitPathRev, resolveRev } from "../git/revspec.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { expandTrackedPathsAt } from "./files.js";

/**
 * sd print [-q] <files...> — output file contents at a revision.
 * Prints HEAD content by default; `<path>@<rev>` reads that path at <rev>.
 */
export function registerPrint(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { q?: boolean }) => {
    return runReadCommand("print", globals, async (ctx) => {
      const rs = new ResultSet("print");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        throw new SodaError({ sdMessage: "soda: HEAD is unborn." });
      }
      for (const f of files) {
        const { path: pathPart, rev } = splitPathRev(f);
        const ref = rev ? resolveRev(rev, ctx.repoRoot) : head.sha;
        if (!ref) {
          throw new SodaError({ sdMessage: `soda: cannot resolve revision @${rev}` });
        }
        const matches = expandTrackedPathsAt(pathPart, ref, ctx);
        const rels = matches.length > 0 ? matches : [repoRelative(resolveFileArg(pathPart, ctx), ctx)];
        for (const rel of rels) {
          const depot = `//depot/${rel}`;
          const blob = lookupBlobAt(ref, rel, ctx.repoRoot);
          if (!blob) {
            const at = rev ? `@${rev}` : "";
            rs.addRecord(
              [{ tag: "error", value: `${depot}${at} - no such file in depot` }],
              `${depot}${at} - no such file in depot`,
            );
            continue;
          }
          const content = catBlob(blob, ctx.repoRoot).toString("utf8");
          const revLabel = rev ?? "head";
          const header = cmdOpts.q ? "" : `${depot}#${revLabel} - ${blob.substring(0, 7)}\n`;
          rs.addRecord([{ tag: "path", value: depotToRepoRel(depot) }, { tag: "content", value: content }], header + content);
        }
      }
      return rs;
    });
  };
}
