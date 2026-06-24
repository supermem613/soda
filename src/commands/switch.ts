import { ResultSet } from "../domain/ResultSet.js";
import { runMutatingCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { SodaError } from "../errors.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd switch <name> [-c] — move onto another branch.
 *
 *   sd switch <name>       check out an existing branch
 *   sd switch -c <name>    create <name> at HEAD and check it out
 *
 * This is a working-tree operation: git carries or refuses uncommitted changes
 * exactly as `git switch` would. The workspace re-syncs to the new tree on the
 * next sd command via auto-discovery, so opened files always reflect reality.
 */
export function registerSwitch(globals: SdGlobalOpts) {
  return async (name: string, cmdOpts: { c?: boolean }) => {
    return runMutatingCommand("switch", globals, "switching branches", async (ctx) => {
      // A pending merge is anchored to the stream it targets; moving HEAD away
      // would let a later submit finalize it from the wrong context, the same way
      // a stream switch would. Refuse until the merge is finalized.
      if (mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
        throw new SodaError({
          sdMessage: "soda: a stream merge is in progress; finalize it before switching branches.",
          hint: "Resolve each file ('sd resolve <file> --accept <ref>'), then 'sd submit'. 'sd conflicts' lists what remains.",
        });
      }
      const args = cmdOpts.c ? ["switch", "-c", name] : ["switch", name];
      const r = git(args, { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        throw new SodaError({
          sdMessage: `sd switch: ${r.stderr.trim() || `cannot switch to '${name}'.`}`,
          hint: "Run 'sd branch' to list branches, or 'sd switch -c <name>' to create one.",
        });
      }
      const rs = new ResultSet("switch");
      rs.addRecord(
        [
          { tag: "action", value: cmdOpts.c ? "created" : "switched" },
          { tag: "branch", value: name },
        ],
        `Switched to branch ${name}.`,
      );
      return rs;
    });
  };
}
