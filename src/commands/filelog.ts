import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath, repoRelative } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { mintLazy } from "../sidecar/revmap.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd filelog [-m N] <files...> — show revision history for file(s).
 */
export function registerFilelog(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { m?: string }) => {
    return runCommand("filelog", globals, async (ctx) => {
      const rs = new ResultSet("filelog");
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      for (const f of files) {
        const abs = resolveFileArg(f, ctx);
        const rel = repoRelative(abs, ctx);
        const depot = toDepotPath(abs, ctx);
        const r = git(["log", `-${max}`, "--pretty=format:%H%x09%s%x09%ad", "--date=iso-strict", "--follow", "--", rel], { cwd: ctx.repoRoot });
        if (r.status !== 0) {
          continue;
        }
        rs.addRecord([{ tag: "depotFile", value: depot }], `${depot}`);
        for (const line of r.stdout.split(/\r?\n/)) {
          if (!line) {
            continue;
          }
          const [sha, subj, when] = line.split("\t");
          const cl = await mintLazy(ctx.repoId, ctx.meta.clonePrefix, sha);
          rs.addRecord(
            [
              { tag: "change", value: cl },
              { tag: "date", value: when },
              { tag: "description", value: subj },
            ],
            `... #${cl} change ${cl} edit on ${when} '${subj}'`,
          );
        }
      }
      return rs;
    });
  };
}
