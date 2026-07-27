import { StructuredResult } from "../domain/StructuredResult.js";
import path from "node:path";
import { resolveFileArg, runReadCommand, toDepotPath, repoRelative, depotToRepoRel } from "../runtime.js";
import { pal } from "../git/pal.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { expandTrackedPathsAt } from "./files.js";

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
    return runReadCommand("filelog", globals, async (ctx) => {
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      const result: FilelogFile[] = [];
      for (const f of files) {
        const matches = expandTrackedPathsAt(f, "HEAD", ctx);
        const rels = matches.length > 0 ? matches : [repoRelative(resolveFileArg(f, ctx), ctx)];
        for (const rel of rels) {
          const depot = toDepotPath(path.join(ctx.repoRoot, rel), ctx);
          const r = pal.commit.logFormat([`-${max}`, "--pretty=format:%H%x09%s%x09%ad", "--date=iso-strict", "--follow", "--", rel], ctx.repoRoot);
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
      }
      return new StructuredResult("filelog", { files: result });
    });
  };
}
