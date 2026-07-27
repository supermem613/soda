import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { runReadCommand } from "../runtime.js";
import { pal } from "../git/pal.js";
import { readHeadDirect } from "../git/head.js";
import { splitPathRev, resolveRev } from "../git/revspec.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import { invocationWorkingDir } from "./pathPolicy.js";

/**
 * sd files <pattern...> — list tracked files matching repo-relative glob(s).
 *
 * Lists via `git ls-tree -r <ref> --name-only` filtered in-process, where
 * <ref> is HEAD unless a `<pattern>@<rev>` revspec selects another commit. A
 * legacy `//depot/` prefix on a pattern is tolerated and stripped so old specs
 * do not break, but the output is git-native: repo-relative POSIX paths only,
 * with no synthetic revision or action stamp.
 */
export function registerFiles(globals: SdGlobalOpts) {
  return async (patterns: string[]) => {
    return runReadCommand("files", globals, async (ctx) => {
      const rs = new ResultSet("files");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        return rs;
      }

      // A revspec may ride on any pattern arg; it applies to the whole query.
      // Two different revs in one query are ambiguous and rejected.
      let ref = head.sha;
      let revLabel: string | null = null;
      const rawPatterns = patterns.length === 0 ? ["**"] : patterns;
      const patternsRel: string[] = [];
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

export function expandTrackedPathsAt(rawPath: string, ref: string, ctx: SdContext): string[] {
  const r = pal.commit.lsTreeNameOnly(ref, ctx.repoRoot);
  if (r.status !== 0) {
    return [];
  }
  const all = r.stdout.split(/\r?\n/).filter(Boolean);
  const regexes = buildTrackedPathPatterns(rawPath, ctx, all).map((pattern) => globToRegex(pattern));
  return all.filter((repoRel) => regexes.some((re) => re.test(repoRel)));
}

export function buildTrackedPathPatterns(rawPath: string, ctx: SdContext, trackedPaths: readonly string[]): string[] {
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

function resolveFromInvocation(ctx: SdContext, rawPath: string): string {
  if (path.isAbsolute(rawPath)) {
    return rawPath;
  }
  return path.resolve(invocationWorkingDir(ctx.globals), rawPath);
}

function invocationRepoRel(ctx: SdContext): string {
  const rel = path.relative(ctx.repoRoot, invocationWorkingDir(ctx.globals));
  if (rel === "" || rel === ".") {
    return "";
  }
  if (rel.startsWith("..") || path.isAbsolute(rel)) {
    return "";
  }
  return rel.split(path.sep).join("/");
}

const TRIDOT = "\u0001";
const STAR = "\u0002";
const QMARK = "\u0003";
const TRIDOT_RE = new RegExp(TRIDOT, "g");
const STAR_RE = new RegExp(STAR, "g");
const QMARK_RE = new RegExp(QMARK, "g");

export function globToRegex(glob: string): RegExp {
  // Tokenize wildcards first, escape literals, then re-inject regex bits.
  let s = glob
    .replace(/\.\.\./g, TRIDOT)
    .replace(/\*/g, STAR)
    .replace(/\?/g, QMARK);
  s = s.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  s = s.replace(TRIDOT_RE, ".*").replace(STAR_RE, "[^/]*").replace(QMARK_RE, ".");
  return new RegExp(`^${s}$`);
}

function hasWildcard(spec: string): boolean {
  return spec.includes("*") || spec.includes("?") || spec.includes("...");
}
