import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd branch [name] [-d <name>] — list, create, or delete branches.
 *
 *   sd branch              list local branches (current marked with `*`)
 *   sd branch <name>       create <name> at HEAD (does not switch)
 *   sd branch -d <name>    delete <name> (refuses unmerged, like git -d)
 *
 * Creation does not check out the branch; use `sd switch` to move onto it.
 */
export function registerBranch(globals: SdGlobalOpts) {
  return async (name: string | undefined, cmdOpts: { d?: string }) => {
    return runCommand("branch", globals, async (ctx) => {
      const rs = new ResultSet("branch");

      if (cmdOpts.d !== undefined) {
        const r = git(["branch", "-d", cmdOpts.d], { cwd: ctx.repoRoot });
        if (r.status !== 0) {
          throw new SodaError({
            sdMessage: `sd branch: cannot delete '${cmdOpts.d}': ${r.stderr.trim()}`,
            hint: "The branch may be unmerged. Use 'git branch -D' to force-delete.",
          });
        }
        rs.addRecord(
          [
            { tag: "action", value: "deleted" },
            { tag: "name", value: cmdOpts.d },
          ],
          `Deleted branch ${cmdOpts.d}.`,
        );
        return rs;
      }

      if (name !== undefined) {
        const r = git(["branch", name], { cwd: ctx.repoRoot });
        if (r.status !== 0) {
          throw new SodaError({
            sdMessage: `sd branch: cannot create '${name}': ${r.stderr.trim()}`,
            hint: "Pick a name that does not already exist and is a valid git ref.",
          });
        }
        rs.addRecord(
          [
            { tag: "action", value: "created" },
            { tag: "name", value: name },
          ],
          `Created branch ${name}.`,
        );
        return rs;
      }

      const r = git(
        ["branch", "--format=%(refname:short)%09%(HEAD)%09%(objectname:short)"],
        { cwd: ctx.repoRoot },
      );
      if (r.status !== 0) {
        throw new SodaError({ sdMessage: `sd branch: ${r.stderr.trim() || "could not list branches."}` });
      }
      for (const line of r.stdout.split(/\r?\n/)) {
        if (!line.trim()) {
          continue;
        }
        const [bname, marker, sha] = line.split("\t");
        const current = marker === "*";
        rs.addRecord(
          [
            { tag: "name", value: bname },
            { tag: "current", value: current },
            { tag: "head", value: sha ?? "" },
          ],
          `${current ? "* " : "  "}${bname}\t${sha ?? ""}`,
        );
      }
      return rs;
    });
  };
}
