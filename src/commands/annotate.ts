import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runReadCommand, repoRelative } from "../runtime.js";
import { splitPathRev, resolveRev } from "../git/revspec.js";
import { pal } from "../git/pal.js";
import { parsePorcelainBlame } from "../git/blame.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd annotate <path> — per-line blame as structured JSON.
 *
 * Replaces `git blame`. Each record carries the line number, the full commit
 * sha that last touched it, the author, and the commit date. `<path>@<rev>`
 * annotates the file as of that revision. PAL is the git boundary; this command
 * only shapes the porcelain the parser returns.
 */
export function registerAnnotate(globals: SdGlobalOpts) {
  return async (target: string) => {
    return runReadCommand("annotate", globals, async (ctx) => {
      const rs = new ResultSet("annotate");
      const { path: pathPart, rev } = splitPathRev(target);
      const rel = repoRelative(resolveFileArg(pathPart, ctx), ctx);

      let resolvedRev: string | undefined;
      if (rev) {
        const sha = resolveRev(rev, ctx.repoRoot);
        if (!sha) {
          throw new SodaError({ sdMessage: `soda: cannot resolve revision @${rev}` });
        }
        resolvedRev = sha;
      }

      const result = pal.blame.revPath({ cwd: ctx.repoRoot, repoRelPath: rel, rev: resolvedRev });
      if (result.status !== 0) {
        const detail = (result.stderr || result.stdout || "unknown git blame error").trim();
        throw new SodaError({ sdMessage: `soda: cannot annotate ${rel}: ${detail}` });
      }

      for (const rec of parsePorcelainBlame(result.stdout)) {
        rs.addRecord(
          [
            { tag: "line", value: rec.line },
            { tag: "sha", value: rec.commit },
            { tag: "author", value: rec.author },
            { tag: "email", value: rec.email },
            { tag: "date", value: toIsoDate(rec.date) },
            { tag: "summary", value: rec.summary },
          ],
          `${rec.commit.substring(0, 8)} ${String(rec.line).padStart(4)} ${rec.author}`,
        );
      }
      return rs;
    });
  };
}

// git blame --line-porcelain reports author-time as epoch seconds. Emit an ISO
// timestamp so the structured record is unambiguous; leave a blank field blank.
function toIsoDate(authorTime: string): string {
  if (!authorTime) {
    return "";
  }
  const seconds = Number(authorTime);
  if (!Number.isFinite(seconds)) {
    return authorTime;
  }
  return new Date(seconds * 1000).toISOString();
}
