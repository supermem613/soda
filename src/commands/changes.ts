import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { mintLazy } from "../sidecar/revmap.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd changes [-m <count>] [pattern...] — list submitted changelists.
 *
 * Walks git log on HEAD, lazily minting a CL number for each commit not
 * already in the revmap.
 */
export function registerChanges(globals: SdGlobalOpts) {
  return async (_patterns: string[], cmdOpts: { m?: string }) => {
    return runCommand("changes", globals, async (ctx) => {
      const rs = new ResultSet("changes");
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      const r = git(["log", `-${max}`, "--pretty=format:%H%x09%s%x09%ad", "--date=iso-strict"], { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        return rs;
      }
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
          `Change ${cl} on ${when} 'by soda' '${subj}'`,
        );
      }
      return rs;
    });
  };
}
