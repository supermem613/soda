import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  invocationWorkingDir
} from "./chunk-ANZCHQB5.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  pal,
  resolveRev,
  splitPathRev
} from "./chunk-EV4QPXXP.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";

// src/commands/files.ts
import path from "node:path";
function registerFiles(globals) {
  return async (patterns) => {
    return runReadCommand("files", globals, async (ctx) => {
      const rs = new ResultSet("files");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        return rs;
      }
      let ref = head.sha;
      let revLabel = null;
      const rawPatterns = patterns.length === 0 ? ["**"] : patterns;
      const patternsRel = [];
      for (const raw of rawPatterns) {
        const { path: pathPart, rev } = splitPathRev(raw);
        if (rev) {
          if (revLabel && revLabel !== rev) {
            throw new SodaError({ sdMessage: "soda: one revision per files query." });
          }
          const resolved = resolveRev(rev, ctx.repoRoot);
          if (!resolved) {
            throw new SodaError({ sdMessage: `soda: cannot resolve revision @${rev}` });
          }
          ref = resolved;
          revLabel = rev;
        }
        patternsRel.push((pathPart || "**").replace(/^\/\/depot\//, ""));
      }
      const r = pal.commit.lsTreeNameOnly(ref, ctx.repoRoot);
      if (r.status !== 0) {
        return rs;
      }
      const all = r.stdout.split(/\r?\n/).filter(Boolean);
      const regexes = patternsRel.flatMap((p) => buildTrackedPathPatterns(p, ctx, all)).map((p) => globToRegex(p));
      for (const f of all) {
        if (regexes.some((re) => re.test(f))) {
          rs.addRecord([{ tag: "path", value: f }], f);
        }
      }
      return rs;
    });
  };
}
function expandTrackedPathsAt(rawPath, ref, ctx) {
  const r = pal.commit.lsTreeNameOnly(ref, ctx.repoRoot);
  if (r.status !== 0) {
    return [];
  }
  const all = r.stdout.split(/\r?\n/).filter(Boolean);
  const regexes = buildTrackedPathPatterns(rawPath, ctx, all).map((pattern) => globToRegex(pattern));
  return all.filter((repoRel) => regexes.some((re) => re.test(repoRel)));
}
function buildTrackedPathPatterns(rawPath, ctx, trackedPaths) {
  const cleaned = (rawPath || ".").replace(/^\/\/depot\//, "").replace(/^\.\//, "");
  const cwdRel = invocationRepoRel(ctx);
  if (cleaned === "." || cleaned === "" || cleaned === "...") {
    return [cwdRel ? `${cwdRel}/...` : "..."];
  }
  if (hasWildcard(cleaned)) {
    return [cleaned];
  }
  const absolute = resolveFromInvocation(ctx, cleaned);
  const repoRel = path.relative(ctx.repoRoot, absolute).split(path.sep).join("/");
  if (repoRel === "" || repoRel === ".") {
    return ["..."];
  }
  const patterns = [repoRel];
  const prefix = `${repoRel}/`;
  if (cleaned.endsWith("/") || trackedPaths.some((candidate) => candidate.startsWith(prefix))) {
    patterns.push(`${repoRel}/...`);
  }
  return patterns;
}
function resolveFromInvocation(ctx, rawPath) {
  if (path.isAbsolute(rawPath)) {
    return rawPath;
  }
  return path.resolve(invocationWorkingDir(ctx.globals), rawPath);
}
function invocationRepoRel(ctx) {
  const rel = path.relative(ctx.repoRoot, invocationWorkingDir(ctx.globals));
  if (rel === "" || rel === ".") {
    return "";
  }
  if (rel.startsWith("..") || path.isAbsolute(rel)) {
    return "";
  }
  return rel.split(path.sep).join("/");
}
var TRIDOT = "";
var STAR = "";
var QMARK = "";
var TRIDOT_RE = new RegExp(TRIDOT, "g");
var STAR_RE = new RegExp(STAR, "g");
var QMARK_RE = new RegExp(QMARK, "g");
function globToRegex(glob) {
  let s = glob.replace(/\.\.\./g, TRIDOT).replace(/\*/g, STAR).replace(/\?/g, QMARK);
  s = s.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  s = s.replace(TRIDOT_RE, ".*").replace(STAR_RE, "[^/]*").replace(QMARK_RE, ".");
  return new RegExp(`^${s}$`);
}
function hasWildcard(spec) {
  return spec.includes("*") || spec.includes("?") || spec.includes("...");
}

export {
  registerFiles,
  expandTrackedPathsAt,
  buildTrackedPathPatterns,
  globToRegex
};
