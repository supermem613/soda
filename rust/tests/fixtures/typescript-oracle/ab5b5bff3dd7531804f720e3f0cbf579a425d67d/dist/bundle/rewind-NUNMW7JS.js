import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  globToRegex
} from "./chunk-RU7DOJJ5.js";
import "./chunk-ANZCHQB5.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  autoDiscoverPending,
  guardedMutation,
  repoRelative,
  resolveFileArg,
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  findOpenedFile,
  pal,
  readPending,
  resolveRev,
  splitPathRev
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/rewind.ts
import path from "node:path";
function registerRewind(globals) {
  return async (spec, cmdOpts) => {
    return runCommand("rewind", globals, async (ctx) => {
      const { path: rawPath, rev } = splitPathRev(spec);
      if (!rawPath) {
        throw new SodaError({ sdMessage: `soda: rewind needs a path: <pathspec>[@<rev>].` });
      }
      const revToken = rev ?? "HEAD";
      const sha = resolveRev(revToken, ctx.repoRoot);
      if (!sha) {
        throw new SodaError({ sdMessage: `soda: cannot resolve revision @${revToken}.` });
      }
      const matches = expandTrackedPaths(rawPath, sha, ctx);
      if (matches.length === 0) {
        throw new SodaError({ sdMessage: `soda: no tracked paths matched ${rawPath}.` });
      }
      const rs = new ResultSet("rewind");
      if (cmdOpts.n) {
        for (const repoRel of matches) {
          rs.addRecord(
            [{ tag: "status", value: "preview" }, { tag: "path", value: repoRel }, { tag: "rev", value: revToken }, { tag: "commit", value: sha }],
            `would rewind ${repoRel} to ${sha} (@${revToken}).`
          );
        }
        return rs;
      }
      if (!cmdOpts.f) {
        const pending = readPending(ctx.workspaceDir, ctx.wtName);
        for (const repoRel of matches) {
          const abs = path.resolve(ctx.repoRoot, repoRel);
          if (findOpenedFile(pending, abs)) {
            throw new SodaError({
              sdMessage: `soda: ${repoRel} is opened.`,
              hint: "Revert it first, or pass -f."
            });
          }
        }
      }
      await guardedMutation(ctx.workspaceDir, ctx.wtName, "rewinding files", async () => {
        for (const repoRel of matches) {
          globals.undoWorktreeRecorder?.record(repoRel);
        }
        for (const repoRel of matches) {
          const co = pal.worktree.checkoutPath(sha, repoRel, ctx.repoRoot);
          if (co.status !== 0) {
            throw new SodaError({ sdMessage: `soda: failed to rewind ${repoRel}@${revToken}: ${co.stderr.trim()}` });
          }
        }
      });
      await autoDiscoverPending(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
      for (const repoRel of matches) {
        rs.addRecord(
          [{ tag: "status", value: "rewound" }, { tag: "path", value: repoRel }, { tag: "rev", value: revToken }, { tag: "commit", value: sha }],
          `Rewound ${repoRel} to ${sha} (@${revToken}).`
        );
      }
      return rs;
    });
  };
}
function expandTrackedPaths(rawPath, ref, ctx) {
  const r = pal.commit.lsTreeNameOnly(ref, ctx.repoRoot);
  if (r.status !== 0) {
    return [];
  }
  const all = r.stdout.split(/\r?\n/).filter(Boolean);
  const patterns = buildMatchPatterns(rawPath, ctx, all);
  const regexes = patterns.map((pattern) => globToRegex(pattern));
  return all.filter((repoRel) => regexes.some((re) => re.test(repoRel)));
}
function buildMatchPatterns(rawPath, ctx, trackedPaths) {
  const cleaned = rawPath.replace(/^\/\/depot\//, "");
  if (cleaned === "." || cleaned === "./") {
    const repoRel2 = repoRelative(resolveFileArg(cleaned, ctx), ctx);
    return [repoRel2 === "" || repoRel2 === "." ? "..." : `${repoRel2}/...`];
  }
  if (hasWildcard(cleaned)) {
    return [cleaned];
  }
  const repoRel = repoRelative(resolveFileArg(cleaned, ctx), ctx);
  if (repoRel === "" || repoRel === ".") {
    return ["..."];
  }
  const patterns = [repoRel];
  const prefix = `${repoRel}/`;
  const explicitDir = cleaned.endsWith("/");
  const hasChildren = trackedPaths.some((candidate) => candidate.startsWith(prefix));
  if (explicitDir || hasChildren) {
    patterns.push(`${repoRel}/...`);
  }
  return patterns;
}
function hasWildcard(spec) {
  return spec.includes("*") || spec.includes("?") || spec.includes("...");
}
export {
  registerRewind
};
