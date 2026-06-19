import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd changes [-m <count>] [-u <user>] [pattern...]
 *
 * Lists submitted changes by walking git log on HEAD. Pending (in-flight)
 * changelists are surfaced by `sd opened`, which is the current-repo
 * per-CL view; `changes` is submitted-history only.
 *
 * -m <count>      max revisions to list (default 25).
 * -u <user>       filter submitted changes by git author. Substring match
 *                 against both author name and email.
 */
export function registerChanges(globals: SdGlobalOpts) {
  return async (
    _patterns: string[],
    cmdOpts: { m?: string; u?: string },
  ) => {
    return runCommand("changes", globals, async (ctx) => {
      const rs = new ResultSet("changes");
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      // -u is consumed by the SD-style global preprocessor before commander
      // sees per-command flags. Per-command -u is therefore captured into
      // globals.user; we read it from there so both `sd changes -u alice`
      // and `sd -u alice changes` behave the same.
      const userFilter = cmdOpts.u ?? globals.user;

      // Walk git log on HEAD, lazily minting CL numbers.
      // %an is author name, %ae is author email.
      const r = git(
        ["log", `-${max}`, "--pretty=format:%H%x09%s%x09%ad%x09%an%x09%ae", "--date=iso-strict"],
        { cwd: ctx.repoRoot },
      );
      if (r.status !== 0) {
        return rs;
      }
      const userMatch = userFilter ? userFilter.toLowerCase() : null;
      for (const line of r.stdout.split(/\r?\n/)) {
        if (!line) {
          continue;
        }
        const [sha, subj, when, an, ae] = line.split("\t");
        if (userMatch !== null) {
          const hay = `${an} <${ae}>`.toLowerCase();
          if (!hay.includes(userMatch)) {
            continue;
          }
        }
        // Submitted change identity IS the git commit sha. We emit the full
        // 40-char sha so it round-trips into sd describe/undo/pack and raw
        // git without any translation layer.
        const cl = sha;
        rs.addRecord(
          [
            { tag: "cl", value: cl },
            { tag: "date", value: when },
            { tag: "user", value: an },
            { tag: "description", value: subj },
          ],
          `Change ${cl} on ${when} by '${an}' '${subj}'`,
        );
      }
      return rs;
    });
  };
}
