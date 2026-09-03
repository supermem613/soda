import { StructuredResult } from "../domain/StructuredResult.js";
import path from "node:path";
import { resolveFileArg, runReadCommand, toDepotPath, repoRelative, depotToRepoRel } from "../runtime.js";
import { pal } from "../git/pal.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { expandTrackedPathsAt } from "./files.js";
import { SodaError } from "../errors.js";

interface FilelogRevision {
  cl: string;
  date: string;
  description: string;
}

interface FilelogFile {
  path: string;
  revisions: FilelogRevision[];
}

interface FileLineHistoryFile {
  path: string;
  startCl: string;
  range: {
    start: number;
    end: number;
  };
  revisions: Array<FilelogRevision & {
    parents: string[];
    diff: string;
  }>;
}

interface FileLineRange {
  start: number;
  end: number;
}

function parseLineRange(value: string): FileLineRange {
  const match = /^([1-9]\d*),([1-9]\d*)$/.exec(value);
  if (!match) {
    throw new SodaError({ sdMessage: "soda: -l requires a one-based inclusive range in start,end form." });
  }
  const start = Number.parseInt(match[1], 10);
  const end = Number.parseInt(match[2], 10);
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end)) {
    throw new SodaError({ sdMessage: "soda: -l requires a one-based inclusive range in start,end form." });
  }
  if (start > end) {
    throw new SodaError({ sdMessage: "soda: -l range start must not exceed range end." });
  }
  return { start, end };
}

/**
 * sd filelog [-m N] <files...> — show revision history for file(s).
 *
 * Each file nests its revisions: `data.files[].revisions[]`, newest first.
 */
export function registerFilelog(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { l?: string; m?: string; s?: string }) => {
    return runReadCommand("filelog", globals, async (ctx) => {
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      if (cmdOpts.s !== undefined && cmdOpts.l !== undefined) {
        throw new SodaError({ sdMessage: "soda: -s and -l cannot be used together." });
      }
      if (cmdOpts.s !== undefined && cmdOpts.s.length === 0) {
        throw new SodaError({ sdMessage: "soda: -s requires non-empty search text." });
      }
      if (cmdOpts.l !== undefined) {
        if (files.length !== 1) {
          throw new SodaError({ sdMessage: "soda: -l requires exactly one file." });
        }
        if (cmdOpts.m !== undefined && (!/^[1-9]\d*$/.test(cmdOpts.m) || !Number.isSafeInteger(max))) {
          throw new SodaError({ sdMessage: "soda: -m requires a positive integer with -l." });
        }
        const range = parseLineRange(cmdOpts.l);
        const rel = repoRelative(resolveFileArg(files[0], ctx), ctx).split(path.sep).join("/");
        if (pal.history.lookupBlobAt("HEAD", rel, ctx.repoRoot) === null) {
          throw new SodaError({ sdMessage: `soda: -l requires one literal file tracked at HEAD: ${files[0]}.` });
        }
        const history = pal.history.fileLineHistory({
          cwd: ctx.repoRoot,
          repoRelPath: rel,
          start: range.start,
          end: range.end,
          max,
        });
        if (!history.ok) {
          throw new SodaError({
            sdMessage: `soda: cannot trace line history for ${rel}: ${history.error}`,
          });
        }
        const depot = toDepotPath(path.join(ctx.repoRoot, rel), ctx);
        const file: FileLineHistoryFile = {
          path: depotToRepoRel(depot),
          startCl: history.startCl,
          range,
          revisions: history.revisions.map((revision) => ({
            cl: revision.cl,
            parents: revision.parents,
            date: revision.date,
            description: revision.description,
            diff: revision.diff,
          })),
        };
        return new StructuredResult("filelog", { file });
      }
      const result: FilelogFile[] = [];
      for (const f of files) {
        const matches = expandTrackedPathsAt(f, "HEAD", ctx);
        const rels = matches.length > 0 ? matches : [repoRelative(resolveFileArg(f, ctx), ctx)];
        for (const rel of rels) {
          const depot = toDepotPath(path.join(ctx.repoRoot, rel), ctx);
          const r = cmdOpts.s === undefined
            ? pal.commit.logFormat([`-${max}`, "--pretty=format:%H%x09%s%x09%ad", "--date=iso-strict", "--follow", "--", rel], ctx.repoRoot)
            : pal.history.fileLogPickaxe({
                cwd: ctx.repoRoot,
                repoRelPath: rel,
                text: cmdOpts.s,
                max,
                follow: true,
              });
          if (r.status !== 0) {
            if (cmdOpts.s !== undefined) {
              const detail = (r.stderr || r.stdout || "unknown git log error").trim();
              throw new SodaError({ sdMessage: `soda: cannot search file history for ${rel}: ${detail}` });
            }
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
