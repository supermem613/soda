import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { splitPathRev, resolveRev } from "../git/revspec.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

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
    return runCommand("files", globals, async (ctx) => {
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
      const regexes = patternsRel.map((p) => globToRegex(p));

      const r = git(["ls-tree", "-r", "--name-only", ref], { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        return rs;
      }
      const all = r.stdout.split(/\r?\n/).filter(Boolean);

      for (const f of all) {
        if (regexes.some((re) => re.test(f))) {
          rs.addRecord([{ tag: "path", value: f }], f);
        }
      }
      return rs;
    });
  };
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
