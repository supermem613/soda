import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readConflicts } from "../sidecar/conflicts.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd conflicts — list the carried conflicts a stream `sd pull` recorded. Each
 * record names the path and owning changelist and which structured sides are
 * present (an add has no `base`; a delete has no `ours`). The materialized
 * markers live in the worktree file; resolve them and run `sd resolve <path>`,
 * or just edit the markers away and the next pull clears the conflict.
 */
export function registerConflicts(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("conflicts", globals, async (ctx) => {
      const rs = new ResultSet("conflicts");
      const { conflicts } = readConflicts(ctx.sidecarDir, ctx.wtName);
      for (const c of conflicts) {
        const fields = [
          { tag: "path", value: c.path },
          ...c.cls.map((cl) => ({ tag: "cl", value: cl })),
          { tag: "base", value: c.base !== null },
          { tag: "ours", value: c.ours !== null },
          { tag: "theirs", value: c.theirs !== null },
        ];
        rs.addRecord(fields, `${c.path} (${c.cls.join(", ")})`);
      }
      return rs;
    });
  };
}
