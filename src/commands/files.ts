import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd files <pattern...> — list files matching depot-style patterns.
 *
 * MVP: convert //depot/<glob> → repo-relative glob, list via
 * `git ls-tree -r HEAD --name-only` filtered in-process.
 */
export function registerFiles(globals: SdGlobalOpts) {
  return async (patterns: string[]) => {
    return runCommand("files", globals, async (ctx) => {
      const rs = new ResultSet("files");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        return rs;
      }

      const r = git(["ls-tree", "-r", "--name-only", head.sha], { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        return rs;
      }
      const all = r.stdout.split(/\r?\n/).filter(Boolean);
      const patternsRel = patterns.length === 0 ? ["**"] : patterns.map((p) => p.replace(/^\/\/depot\//, ""));
      const regexes = patternsRel.map((p) => globToRegex(p));

      for (const f of all) {
        if (regexes.some((re) => re.test(f))) {
          const depot = `//depot/${f}`;
          rs.addRecord(
            [
              { tag: "depotFile", value: depot },
              { tag: "rev", value: "head" },
              { tag: "action", value: "edit" },
            ],
            `${depot}#head - edit`,
          );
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
