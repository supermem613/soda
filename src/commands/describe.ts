import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { clForSha } from "../sidecar/revmap.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd describe [-s] <cls...> — describe one or more changelists (commits).
 *
 * MVP: looks up CL in revmap; if absent, treats argument as a SHA / git rev.
 * Always shows commit header + paths. -s skips file list.
 */
export function registerDescribe(globals: SdGlobalOpts) {
  return async (cls: string[], cmdOpts: { s?: boolean }) => {
    return runCommand("describe", globals, async (ctx) => {
      const rs = new ResultSet("describe");

      for (const cl of cls) {
        const { shaForCl } = await import("../sidecar/revmap.js");
        const sha = shaForCl(ctx.repoId, cl) ?? cl;
        const r = git(["show", "--no-color", "--name-status", cmdOpts.s ? "--stat" : "--patch", sha], { cwd: ctx.repoRoot });
        if (r.status !== 0) {
          rs.addRecord(
            [{ tag: "error", value: `unknown changelist ${cl}` }],
            `Change ${cl} unknown.`,
          );
          continue;
        }
        const mapped = clForSha(ctx.repoId, sha) ?? cl;
        const text = `Change ${mapped} by soda on ${new Date().toISOString()}\n\n${r.stdout}`;
        rs.addRecord(
          [
            { tag: "change", value: mapped },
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
