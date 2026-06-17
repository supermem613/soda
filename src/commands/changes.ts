import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { listRepoIds, listWorktreesForRepo } from "../sidecar/paths.js";
import { readPending } from "../sidecar/pending.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd changes [-m <count>] [-u <user>] [-s <status>] [pattern...]
 *
 * -m <count>      max revisions to list (default 25).
 * -u <user>       filter submitted changes by git author. Substring match
 *                 against both author name and email.
 * -s <status>     'submitted' (default) walks git log, 'pending' scans
 *                 sidecar pending.json across all sidecar repo dirs and
 *                 lists in-flight CLs.
 */
export function registerChanges(globals: SdGlobalOpts) {
  return async (
    _patterns: string[],
    cmdOpts: { m?: string; u?: string; s?: string },
  ) => {
    return runCommand("changes", globals, async (ctx) => {
      const rs = new ResultSet("changes");
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      const status = (cmdOpts.s ?? "submitted").toLowerCase();
      // -u is consumed by the SD-style global preprocessor before commander
      // sees per-command flags. Per-command -u is therefore captured into
      // globals.user; we read it from there so both `sd changes -u alice`
      // and `sd -u alice changes` behave the same.
      const userFilter = cmdOpts.u ?? globals.user;

      if (status === "pending") {
        // Walk all repo sidecar dirs and emit one record per pending CL.
        // The pattern args are ignored for pending — matches SD semantics
        // where -s pending lists CLs, not file paths.
        let emitted = 0;
        for (const repoId of listRepoIds()) {
          for (const wt of listWorktreesForRepo(repoId)) {
            const p = readPending(repoId, wt);
            for (const [cl, ch] of Object.entries(p.changelists)) {
              if (cl === "default" && ch.files.length === 0) {
                continue;
              }
              const desc = (ch.description ?? "").split(/\r?\n/)[0] || "(no description)";
              rs.addRecord(
                [
                  { tag: "change", value: cl },
                  { tag: "status", value: "pending" },
                  { tag: "description", value: desc },
                  { tag: "fileCount", value: ch.files.length },
                  { tag: "repoId", value: repoId },
                  { tag: "worktree", value: wt },
                ],
                `Change ${cl} *pending* '${desc}' (${ch.files.length} file(s))`,
              );
              emitted += 1;
              if (emitted >= max) {
                return rs;
              }
            }
          }
        }
        return rs;
      }

      // submitted: walk git log on HEAD, lazily minting CL numbers.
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
            { tag: "change", value: cl },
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
