import { StructuredResult } from "../domain/StructuredResult.js";
import { resolveFileArg, runCommand, toDepotPath, repoRelative, depotToRepoRel } from "../runtime.js";
import { git } from "../git/plumbing.js";
import type { SdGlobalOpts } from "../domain/types.js";

interface FilelogRevision {
  cl: string;
  date: string;
  description: string;
}

interface FilelogFile {
  path: string;
  revisions: FilelogRevision[];
}

/**
 * sd filelog [-m N] <files...> — show revision history for file(s).
 *
 * Each file nests its revisions: `data.files[].revisions[]`, newest first.
 */
export function registerFilelog(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { m?: string }) => {
    return runCommand("filelog", globals, async (ctx) => {
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      const result: FilelogFile[] = [];
      for (const f of files) {
        const abs = resolveFileArg(f, ctx);
        const rel = repoRelative(abs, ctx);
        const depot = toDepotPath(abs, ctx);
        const r = git(["log", `-${max}`, "--pretty=format:%H%x09%s%x09%ad", "--date=iso-strict", "--follow", "--", rel], { cwd: ctx.repoRoot });
        if (r.status !== 0) {
          continue;
        }
        const revisions: FilelogRevision[] = [];
        for (const line of r.stdout.split(/\r?\n/)) {
          if (!line) {
            continue;
          }
          const [sha, subj, when] = line.split("\t");
          revisions.push({ cl: sha, date: when, description: subj });
        }
        result.push({ path: depotToRepoRel(depot), revisions });
      }
      return new StructuredResult("filelog", { files: result });
    });
  };
}

