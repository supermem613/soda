import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  expandTrackedPathsAt
} from "./chunk-RU7DOJJ5.js";
import "./chunk-ANZCHQB5.js";
import "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  repoRelative,
  resolveFileArg,
  runReadCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  pal
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/filelog.ts
import path from "node:path";
function parseLineRange(value) {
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
function registerFilelog(globals) {
  return async (files, cmdOpts) => {
    return runReadCommand("filelog", globals, async (ctx) => {
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      if (cmdOpts.s !== void 0 && cmdOpts.l !== void 0) {
        throw new SodaError({ sdMessage: "soda: -s and -l cannot be used together." });
      }
      if (cmdOpts.s !== void 0 && cmdOpts.s.length === 0) {
        throw new SodaError({ sdMessage: "soda: -s requires non-empty search text." });
      }
      if (cmdOpts.l !== void 0) {
        if (files.length !== 1) {
          throw new SodaError({ sdMessage: "soda: -l requires exactly one file." });
        }
        if (cmdOpts.m !== void 0 && (!/^[1-9]\d*$/.test(cmdOpts.m) || !Number.isSafeInteger(max))) {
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
          max
        });
        if (!history.ok) {
          throw new SodaError({
            sdMessage: `soda: cannot trace line history for ${rel}: ${history.error}`
          });
        }
        const depot = toDepotPath(path.join(ctx.repoRoot, rel), ctx);
        const file = {
          path: depotToRepoRel(depot),
          startCl: history.startCl,
          range,
          revisions: history.revisions.map((revision) => ({
            cl: revision.cl,
            parents: revision.parents,
            date: revision.date,
            description: revision.description,
            diff: revision.diff
          }))
        };
        return new StructuredResult("filelog", { file });
      }
      const result = [];
      for (const f of files) {
        const matches = expandTrackedPathsAt(f, "HEAD", ctx);
        const rels = matches.length > 0 ? matches : [repoRelative(resolveFileArg(f, ctx), ctx)];
        for (const rel of rels) {
          const depot = toDepotPath(path.join(ctx.repoRoot, rel), ctx);
          const r = cmdOpts.s === void 0 ? pal.commit.logFormat([`-${max}`, "--pretty=format:%H%x09%s%x09%ad", "--date=iso-strict", "--follow", "--", rel], ctx.repoRoot) : pal.history.fileLogPickaxe({
            cwd: ctx.repoRoot,
            repoRelPath: rel,
            text: cmdOpts.s,
            max,
            follow: true
          });
          if (r.status !== 0) {
            if (cmdOpts.s !== void 0) {
              const detail = (r.stderr || r.stdout || "unknown git log error").trim();
              throw new SodaError({ sdMessage: `soda: cannot search file history for ${rel}: ${detail}` });
            }
            continue;
          }
          const revisions = [];
          for (const line of r.stdout.split(/\r?\n/)) {
            if (!line) {
              continue;
            }
            const [sha, subj, when] = line.split("	");
            revisions.push({ cl: sha, date: when, description: subj });
          }
          result.push({ path: depotToRepoRel(depot), revisions });
        }
      }
      return new StructuredResult("filelog", { files: result });
    });
  };
}
export {
  registerFilelog
};
