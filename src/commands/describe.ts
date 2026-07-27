import { ResultSet } from "../domain/ResultSet.js";
import { runReadCommand } from "../runtime.js";
import { pal } from "../git/pal.js";
import { resolveCommit } from "../git/plumbing.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd describe <cls...> — describe one or more changelists (commits).
 *
 * Each argument is resolved with git rev-parse, so a full sha, short sha,
 * branch, tag, or HEAD~N all work. Shows the commit header, the name-status
 * file list, and the patch. The displayed change id is the full commit sha.
 */
export function registerDescribe(globals: SdGlobalOpts) {
  return async (cls: string[]) => {
    return runReadCommand("describe", globals, async (ctx) => {
      const rs = new ResultSet("describe");

      for (const cl of cls) {
        const sha = resolveCommit(cl, ctx.repoRoot);
        if (!sha) {
          rs.addRecord(
            [{ tag: "error", value: `unknown changelist ${cl}` }],
            `Change ${cl} unknown.`,
          );
          continue;
        }
        const r = pal.commit.show(["--no-color", "--name-status", "--patch", sha], ctx.repoRoot);
        if (r.status !== 0) {
          rs.addRecord(
            [{ tag: "error", value: `unknown changelist ${cl}` }],
            `Change ${cl} unknown.`,
          );
          continue;
        }
        const text = `Change ${sha} by soda on ${new Date().toISOString()}\n\n${r.stdout}`;
        rs.addRecord(
          [
            { tag: "cl", value: sha },
            { tag: "commit", value: sha },
            { tag: "body", value: r.stdout },
          ],
          text,
        );
      }
      return rs;
    });
  };
}
